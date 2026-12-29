//! Fleet waits: visible-fleet idle/round conditions and the combined fleet/Inbox wake.

mod baseline;
mod observe;

use std::collections::HashMap;
use std::io::Write;

use tokio::time::Instant;

use client::Client;
use protocol::TaskId;

use super::fleet_scan::{hub_watermark, TaskScan, TaskStep};
use super::resume::{self, Check, ResumeDriver, ResumeInterest};
use super::{finish_wait, pause, Backoff, EventCursor, Target, TARGET_POLL_INTERVAL};
use crate::output::WatchDecision;
use crate::CliError;

pub(super) use baseline::{arm_settled_baseline, verify_pending_baseline};
use observe::{observe_fleet_idle, observe_fleet_round};
pub(super) use observe::{observe_fleet_settled, settled_candidates};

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
    let deadline = super::deadline(timeout_seconds);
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
    // Only `--until settled` compares against the Hub-time watermark.
    let watermark = if matches!(target, Target::Settled) {
        hub_watermark(client, deadline).await?
    } else {
        0
    };
    let mut backoff = Backoff::new();
    let mut scan = TaskScan::new();
    let mut settled_baseline: HashMap<TaskId, u32> = HashMap::new();
    let mut pending_baseline: HashMap<TaskId, u32> = HashMap::new();
    let mut settled_armed = false;
    loop {
        super::emit_resume_diagnostic(resume, stderr);
        let poll_started = Instant::now();
        match resume_settled_step(client, resume, deadline).await? {
            SettledResume::Matched(decision) => return Ok(*decision),
            SettledResume::Pending => pause(deadline, backoff.next_delay()).await?,
            SettledResume::Idle => {}
        }
        let matched = loop {
            match resume_settled_step(client, resume, deadline).await? {
                SettledResume::Matched(decision) => return Ok(*decision),
                SettledResume::Pending => {
                    pause(deadline, backoff.next_delay()).await?;
                }
                SettledResume::Idle => {}
            }
            match scan.next_step(client, deadline).await? {
                TaskStep::Retry => {
                    if resume::pause_or_event(resume, deadline, backoff.next_delay())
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
                                    observe_fleet_settled(client, candidates, deadline).await?,
                                );
                                matches
                            }
                        }
                        _ => {
                            return Err(CliError::Runtime(
                                "internal error: fleet wait requires idle, settled, or round target"
                                    .into(),
                            ));
                        }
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
        let end = super::poll_end(deadline);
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
