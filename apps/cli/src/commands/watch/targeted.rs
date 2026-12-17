//! Targeted and fleet waits: the shared polling loop behind `watch` and `append --wait`.
//!
//! `watch` supports four conditions: terminal (`finished`/`cancelled`), the current
//! actionable Idle, a new Round settlement after the wait begins, and durable settlement of
//! an exact Round number. `append --wait` correlates one accepted control request with the
//! Round it actually affected. Every decision comes from an authoritative Hub read, never
//! from an SSE hint, a heartbeat sample, or a previous Idle.
//!
use std::collections::HashMap;
use std::future::Future;
use std::io::Write;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use tokio::time::Instant;

use client::{Client, ClientError};
use protocol::{
    SnapshotTaskSummary, TaskArchiveFilter, TaskId, TaskListQuery, TaskReadResponse, TaskState,
};

use super::{runtime, Backoff, Target};
use crate::output::{self, AppendOutcome, WatchDecision, WatchTerminal};
use crate::CliError;

/// Fixed bound for `append --wait` when the caller supplies no `--timeout`.
const APPEND_WAIT_BOUND: Duration = Duration::from_secs(300);
/// One polling round's bound for every target read. Bounding the reads together prevents a
/// slow target from consuming the whole-command deadline before another target is read.
const TARGET_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Most target reads kept in flight by one polling round. Bounds aggregate Hub/client fan-out
/// while a slow target still cannot block a later target from being read.
const TARGET_READ_CONCURRENCY: usize = 8;

pub(super) async fn watch<W: Write>(
    client: &Client,
    targets: Vec<String>,
    target: Target,
    timeout_seconds: Option<u64>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let deadline = timeout_seconds.map(|seconds| Instant::now() + Duration::from_secs(seconds));
    let decision = match wait(client, &targets, target, deadline).await {
        Ok(decision) => decision,
        // The deadline can elapse during a read or a pause.
        Err(CliError::Timeout) => WatchDecision::timeout(targets.clone()),
        Err(error) => return Err(error),
    };
    output::watch_decision(stdout, &decision, json)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    match decision.outcome {
        output::WatchOutcome::Timeout => Err(CliError::Timeout),
        output::WatchOutcome::Unavailable => {
            Err(CliError::Runtime(decision.reason.clone().unwrap_or_else(
                || "the requested condition can no longer occur".to_string(),
            )))
        }
        _ => Ok(()),
    }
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
    let decision = match wait_fleet(client, target, deadline).await {
        Ok(decision) => decision,
        Err(CliError::Timeout) => WatchDecision::timeout(Vec::new()),
        Err(error) => return Err(error),
    };
    output::watch_decision(stdout, &decision, json)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    match decision.outcome {
        output::WatchOutcome::Timeout => Err(CliError::Timeout),
        output::WatchOutcome::Unavailable => {
            Err(CliError::Runtime(decision.reason.clone().unwrap_or_else(
                || "the requested condition can no longer occur".to_string(),
            )))
        }
        _ => Ok(()),
    }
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
                    let mut candidates = Vec::new();
                    for task in &tasks {
                        let id = task.id.to_string();
                        let baseline = settled_baseline.get(&id).copied();
                        match baseline {
                            Some(baseline) if task.rounds.settled > baseline => {
                                candidates.push(id);
                            }
                            Some(_) => {}
                            None if task.rounds.settled > 0 => candidates.push(id),
                            None => {
                                settled_baseline.insert(id, 0);
                            }
                        }
                    }
                    observe_fleet_settled(client, candidates, &settled_baseline, deadline).await?
                }
            }
            Target::Terminal => {
                unreachable!("fleet wait requires idle, settled, or round")
            }
        };
        if !matched.is_empty() {
            return Ok(WatchDecision::matched(matched, Vec::new()));
        }
        let delay = TARGET_POLL_INTERVAL.saturating_sub(poll_started.elapsed());
        pause(deadline, delay).await?;
    }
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

/// One poll of one target.
enum Observation {
    /// The requested condition was observed.
    Reached(WatchTerminal),
    /// The first authoritative read for a `--until settled` target; the wait starts here.
    Baseline(u32),
    /// The condition has not been observed yet, but may still occur.
    Pending,
    /// No authoritative response arrived. Back off without resubmitting control.
    Retry,
    /// The condition can no longer occur.
    Impossible(Impossible),
}

/// Why a requested condition can never occur.
enum Impossible {
    /// The exact input was durably rejected without starting work.
    Rejected(String),
    /// The Task became terminal without the requested start or settlement.
    Terminal(String),
    /// The read cannot prove the condition (for example, a one-hop related summary).
    Unavailable(String),
}

impl Impossible {
    fn reason(&self) -> &str {
        match self {
            Self::Rejected(reason) | Self::Terminal(reason) | Self::Unavailable(reason) => reason,
        }
    }
}

/// Read every target within one bounded polling round, keeping at most
/// [`TARGET_READ_CONCURRENCY`] reads in flight. A transient error or read timeout on one
/// target must not prevent observing another target reach the condition. Back off only when
/// every target read failed. Otherwise poll once per second.
async fn wait(
    client: &Client,
    targets: &[String],
    target: Target,
    deadline: Option<Instant>,
) -> Result<WatchDecision, CliError> {
    let mut backoff = Backoff::new();
    let mut settled_baseline: HashMap<String, u32> = HashMap::new();
    loop {
        let poll_started = Instant::now();
        let baselines = settled_baseline.clone();
        let mut observations = stream::iter(targets.iter().enumerate().map(|(index, id)| {
            let baseline = baselines.get(id).copied();
            async move {
                (
                    index,
                    poll_target(client, id, target, baseline, deadline).await,
                )
            }
        }))
        .buffer_unordered(TARGET_READ_CONCURRENCY)
        .collect::<Vec<_>>()
        .await;
        // Completion order is not argument order; restore it before deciding.
        observations.sort_by_key(|(index, _)| *index);
        let mut matched: Vec<Option<WatchTerminal>> = vec![None; targets.len()];
        let mut baselines_seen = Vec::new();
        let mut reached_hub = false;
        let mut impossible = Vec::new();
        for (index, observation) in observations {
            let observation = match observation? {
                Some(observation) => observation,
                None => Observation::Retry,
            };
            reached_hub |= !matches!(observation, Observation::Retry);
            match observation {
                Observation::Reached(entry) => matched[index] = Some(entry),
                Observation::Baseline(settled) => baselines_seen.push((index, settled)),
                Observation::Pending | Observation::Retry => {}
                Observation::Impossible(reason) => {
                    impossible.push(reason.reason().to_string());
                }
            }
        }
        for (index, settled) in baselines_seen {
            settled_baseline.insert(targets[index].clone(), settled);
        }
        if impossible.len() == targets.len() {
            return Ok(WatchDecision::unavailable(
                targets.to_vec(),
                impossible.join(", "),
            ));
        }
        let (found, remaining) = split(targets, &matched);
        if !found.is_empty() {
            return Ok(WatchDecision::matched(found, remaining));
        }
        let delay = if reached_hub {
            backoff.reset();
            TARGET_POLL_INTERVAL.saturating_sub(poll_started.elapsed())
        } else {
            backoff.take()
        };
        pause(deadline, delay).await?;
    }
}

/// Read one target without letting a slow response hold the polling round past its bound or
/// the whole-command deadline.
async fn poll_target(
    client: &Client,
    id: &str,
    target: Target,
    baseline: Option<u32>,
    deadline: Option<Instant>,
) -> Result<Option<Observation>, CliError> {
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Ok(None);
    }
    let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
    let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
    match tokio::time::timeout_at(end, observe(client, id, target, baseline)).await {
        Ok(observation) => observation.map(Some),
        Err(_) => Ok(None),
    }
}

/// Read one watch target once.
async fn observe(
    client: &Client,
    id: &str,
    target: Target,
    baseline: Option<u32>,
) -> Result<Observation, CliError> {
    let task_id = TaskId::new(id);
    match target {
        Target::Terminal | Target::Idle => match client.get_task(&task_id).await {
            Ok(read) => Ok(state_observation(&read, target)),
            Err(error) if error.is_retryable() => Ok(Observation::Retry),
            Err(error) => Err(runtime(error)),
        },
        Target::Settled => match client.get_task(&task_id).await {
            Ok(TaskReadResponse::Full { task, .. }) => {
                let protected =
                    task.claimed_worker_id.is_some() && task.claim_released_at_ms.is_none();
                if baseline.is_some_and(|baseline| task.rounds.settled > baseline) {
                    return Ok(Observation::Reached(WatchTerminal::round(
                        task.id.to_string(),
                        task.rounds.settled,
                    )));
                }
                if task.state.is_terminal() && !protected {
                    return Ok(Observation::Impossible(Impossible::Terminal(format!(
                        "Task {} is {} and cannot settle another Round",
                        task.id,
                        task.state.as_str()
                    ))));
                }
                Ok(match baseline {
                    Some(_) => Observation::Pending,
                    None => Observation::Baseline(task.rounds.settled),
                })
            }
            Ok(TaskReadResponse::Related { .. }) => {
                Ok(Observation::Impossible(Impossible::Unavailable(
                    "Waiting for Round settlement requires full Task access".to_owned(),
                )))
            }
            Err(error) if error.is_retryable() => Ok(Observation::Retry),
            Err(error) => Err(runtime(error)),
        },
        Target::Round(number) => match client.round(&task_id, number).await {
            // A Round is durably settled only once it carries an end time; an open Round
            // never satisfies the wait.
            Ok(detail) if detail.summary.ended_at_ms.is_some() => Ok(Observation::Reached(
                WatchTerminal::round(id.to_string(), number),
            )),
            Ok(_) => impossible_if_terminal(client, &task_id, number, "settle").await,
            Err(error) if is_not_found(&error) => {
                impossible_if_terminal(client, &task_id, number, "start").await
            }
            Err(error) if error.is_retryable() => Ok(Observation::Retry),
            Err(error) => Err(runtime(error)),
        },
    }
}

/// A terminal Task can never start or settle the named Round; report that instead of waiting
/// for a deadline that cannot succeed.
async fn impossible_if_terminal(
    client: &Client,
    task_id: &TaskId,
    number: u32,
    verb: &str,
) -> Result<Observation, CliError> {
    match client.get_task(task_id).await {
        Ok(read) => {
            let state = read_state(&read);
            if matches!(&read, TaskReadResponse::Related { .. }) {
                return Ok(Observation::Impossible(Impossible::Unavailable(format!(
                    "Round {number} requires full Task access"
                ))));
            }
            // A terminal Task still owing a protected claim can report and settle work that
            // was accepted before cancellation. Its Round numbers are gapless and monotonic,
            // so only the open Round or a not-yet-observed later number remains possible; an
            // older missing number can never appear. A released claim proves no further
            // report can come.
            let protected = matches!(
                &read,
                TaskReadResponse::Full { task, .. }
                    if task.claimed_worker_id.is_some()
                        && task.claim_released_at_ms.is_none()
                        && (task.rounds.current == Some(number) || number > task.rounds.observed)
            );
            if state.is_terminal() && !protected {
                Ok(Observation::Impossible(Impossible::Terminal(format!(
                    "Round {number} cannot {verb}: the Task is already {}",
                    state.as_str()
                ))))
            } else {
                Ok(Observation::Pending)
            }
        }
        Err(error) if error.is_retryable() => Ok(Observation::Retry),
        Err(error) => Err(runtime(error)),
    }
}

fn state_observation(read: &TaskReadResponse, target: Target) -> Observation {
    match target {
        Target::Terminal => {
            let state = read_state(read);
            if state.is_terminal() {
                Observation::Reached(WatchTerminal::task(read_id(read), state))
            } else {
                Observation::Pending
            }
        }
        Target::Idle => match read {
            // Actionable Idle requires the Hub to prove a usable live control channel from
            // current-connection freshness data; a related summary never proves control.
            TaskReadResponse::Full { task, .. }
                if matches!(task.state, TaskState::Execution(protocol::TaskStatus::Idle))
                    && task.control_available =>
            {
                Observation::Reached(WatchTerminal::task(task.id.to_string(), task.state))
            }
            TaskReadResponse::Full { task, .. }
                if task.state.is_terminal()
                    || matches!(
                        task.state,
                        TaskState::Execution(protocol::TaskStatus::Closing)
                    ) =>
            {
                Observation::Impossible(Impossible::Terminal(format!(
                    "Task {} is {} and cannot become idle",
                    task.id,
                    task.state.as_str()
                )))
            }
            TaskReadResponse::Related { .. } => Observation::Impossible(Impossible::Unavailable(
                "Waiting for Idle requires full Task access".to_owned(),
            )),
            _ => Observation::Pending,
        },
        Target::Settled | Target::Round(_) => {
            unreachable!("state_observation is only for terminal and idle targets")
        }
    }
}

/// The result of correlating one accepted `append` with the Round it affected.
pub(crate) struct AppendWaitResult {
    pub outcome: AppendOutcome,
    pub round_number: Option<u32>,
    pub reason: Option<String>,
}

/// Correlate one accepted control request with the Round it actually affected.
///
/// Success always requires the exact Round to be durably settled; an open Round never
/// satisfies `--wait`. With `starts_round == true` the settled Round must carry this exact
/// `requestId`; a different request that started the anticipated Round, a durable
/// `lastRejectedRequestId` match, or a terminal Task that never settled it is a distinct
/// nonzero outcome, never a success and never inferred from a previous Idle. With
/// `starts_round == false` the wait requires the exact returned active Round to settle. The
/// wait is bounded by `timeout_seconds`, or the fixed bound when none is supplied.
pub(crate) async fn wait_for_append(
    client: &Client,
    task_id: &TaskId,
    request_id: &str,
    round_number: Option<u32>,
    starts_round: bool,
    timeout_seconds: Option<u64>,
) -> Result<AppendWaitResult, CliError> {
    let Some(number) = round_number else {
        return Ok(AppendWaitResult {
            outcome: AppendOutcome::Unavailable,
            round_number: None,
            reason: Some("the Hub reply named no Round to correlate".to_string()),
        });
    };
    let bound = timeout_seconds.map_or(APPEND_WAIT_BOUND, Duration::from_secs);
    let deadline = Instant::now() + bound;
    let mut backoff = Backoff::new();
    loop {
        let observation = before(
            Some(deadline),
            poll_append(client, task_id, number, request_id, starts_round),
        )
        .await;
        match observation {
            Ok(Observation::Reached(_)) => {
                return Ok(AppendWaitResult {
                    outcome: AppendOutcome::Settled,
                    round_number: Some(number),
                    reason: None,
                });
            }
            Ok(wait @ (Observation::Pending | Observation::Retry)) => {
                let delay = if matches!(wait, Observation::Retry) {
                    backoff.take()
                } else {
                    backoff.reset();
                    Duration::from_secs(1)
                };
                if pause(Some(deadline), delay).await.is_err() {
                    return Ok(AppendWaitResult {
                        outcome: AppendOutcome::Timeout,
                        round_number: Some(number),
                        reason: Some(format!(
                            "Round {number} was not observed within the bounded wait"
                        )),
                    });
                }
            }
            Ok(Observation::Impossible(reason)) => {
                let outcome = match reason {
                    Impossible::Rejected(_) => AppendOutcome::Rejected,
                    Impossible::Terminal(_) => AppendOutcome::Terminal,
                    Impossible::Unavailable(_) => AppendOutcome::Unavailable,
                };
                return Ok(AppendWaitResult {
                    outcome,
                    round_number: Some(number),
                    reason: Some(reason.reason().to_string()),
                });
            }
            Ok(Observation::Baseline(_)) => unreachable!("append correlation has no baseline"),
            // The deadline can elapse during a poll; report it as a timeout outcome.
            Err(CliError::Timeout) => {
                return Ok(AppendWaitResult {
                    outcome: AppendOutcome::Timeout,
                    round_number: Some(number),
                    reason: Some(format!(
                        "Round {number} was not observed within the bounded wait"
                    )),
                });
            }
            Err(error) => return Err(error),
        }
    }
}

/// One poll of an append correlation.
///
/// `--wait` never succeeds on an open Round: it requires the exact Round to be durably
/// settled. With `starts_round == true` the Round must also carry this exact `requestId`; a
/// different request that started the same anticipated Round cannot satisfy this input.
async fn poll_append(
    client: &Client,
    task_id: &TaskId,
    number: u32,
    request_id: &str,
    starts_round: bool,
) -> Result<Observation, CliError> {
    let read = match client.get_task(task_id).await {
        Ok(read) => read,
        Err(error) if error.is_retryable() => return Ok(Observation::Retry),
        Err(error) => return Err(runtime(error)),
    };
    let TaskReadResponse::Full { task, .. } = read else {
        return Ok(Observation::Impossible(Impossible::Unavailable(
            "the Task is readable only as a one-hop summary, so no Round can be correlated"
                .to_string(),
        )));
    };
    // Durable proof that this exact input was rejected without starting work.
    if task.last_rejected_request_id.as_deref() == Some(request_id) {
        return Ok(Observation::Impossible(Impossible::Rejected(format!(
            "the input {request_id} was rejected without starting a Round"
        ))));
    }
    let round = match client.round(task_id, number).await {
        Ok(detail) => Some(detail.summary),
        Err(error) if is_not_found(&error) => None,
        Err(error) if error.is_retryable() => return Ok(Observation::Retry),
        Err(error) => return Err(runtime(error)),
    };
    if let Some(summary) = round {
        if starts_round && summary.request_id.as_deref() != Some(request_id) {
            // The anticipated Round was started by a different input; our accepted input can
            // never be proven to have started it.
            return Ok(Observation::Impossible(Impossible::Rejected(format!(
                "Round {number} was started by a different request, not {request_id}"
            ))));
        }
        if summary.ended_at_ms.is_some() {
            return Ok(Observation::Reached(WatchTerminal::round(
                task_id.to_string(),
                number,
            )));
        }
    }
    if task.state.is_terminal() {
        // Cancellation is terminal immediately, but a still-protected claim means the Worker
        // may yet report and settle work it accepted before cancellation. Keep waiting under
        // the caller's bound instead of ending the wait early; a released claim proves the
        // Round can no longer settle, and a gapless number already passed can never appear.
        if task.claimed_worker_id.is_some()
            && task.claim_released_at_ms.is_none()
            && (task.rounds.current == Some(number) || number > task.rounds.observed)
        {
            return Ok(Observation::Pending);
        }
        return Ok(Observation::Impossible(Impossible::Terminal(format!(
            "the Task reached {} without settling Round {number}",
            task.state.as_str()
        ))));
    }
    Ok(Observation::Pending)
}

fn read_id(read: &TaskReadResponse) -> String {
    match read {
        TaskReadResponse::Full { task, .. } => task.id.to_string(),
        TaskReadResponse::Related { summary } => summary.id.to_string(),
    }
}

/// The authoritative status carried by a full or limited one-hop Task read.
fn read_state(read: &TaskReadResponse) -> TaskState {
    match read {
        TaskReadResponse::Full { task, .. } => task.state,
        TaskReadResponse::Related { summary } => summary.state,
    }
}

fn is_not_found(error: &ClientError) -> bool {
    matches!(error, ClientError::Http { status: 404, .. })
}

/// Partition targets into matched entries and remaining IDs, in argument order.
fn split(
    targets: &[String],
    matched: &[Option<WatchTerminal>],
) -> (Vec<WatchTerminal>, Vec<String>) {
    let mut found = Vec::new();
    let mut remaining = Vec::new();
    for (id, matched) in targets.iter().zip(matched) {
        match matched {
            Some(entry) => found.push(entry.clone()),
            None => remaining.push(id.clone()),
        }
    }
    (found, remaining)
}

/// Await one operation, failing with [`CliError::Timeout`] when the whole-command deadline passes.
async fn before<T>(
    deadline: Option<Instant>,
    future: impl Future<Output = Result<T, CliError>>,
) -> Result<T, CliError> {
    match deadline {
        None => future.await,
        Some(deadline) => tokio::time::timeout_at(deadline, future)
            .await
            .map_err(|_| CliError::Timeout)?,
    }
}

/// Sleep for the reconnect delay, but never past the whole-command deadline.
async fn pause(deadline: Option<Instant>, delay: Duration) -> Result<(), CliError> {
    let Some(deadline) = deadline else {
        tokio::time::sleep(delay).await;
        return Ok(());
    };
    tokio::time::sleep_until((Instant::now() + delay).min(deadline)).await;
    if Instant::now() >= deadline {
        Err(CliError::Timeout)
    } else {
        Ok(())
    }
}
