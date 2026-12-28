//! `watch`: the global Snapshot/SSE stream, or one of its blocking waits.

use std::io::Write;
use std::time::Duration;

use client::ClientError;
use tokio::time::Instant;

use super::{render_result, runtime};
use crate::args::Command;
use crate::output::{self, WatchDecision, WatchTerminal};
use crate::CliError;

mod append_wait;
mod attention;
mod attention_chat;
mod attention_workers;
mod combined;
mod fleet;
mod fleet_scan;
mod inbox_wait;
mod resume;
mod targeted;

pub(crate) use append_wait::wait_for_append;

/// Run the high-signal attention wait and return its decision without rendering it.
pub(crate) async fn watch_attention_decision(
    client: &client::Client,
    space: Option<protocol::SpaceId>,
    timeout_seconds: Option<u64>,
) -> Result<output::WatchDecision, CliError> {
    attention::decision(client, space, timeout_seconds).await
}

type NativeClient = client::Client;

/// Bound for one wait read, and the target period between polling rounds.
pub(super) const TARGET_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Most candidate reads kept in flight by one polling round.
pub(super) const TARGET_READ_CONCURRENCY: usize = 8;

pub(super) fn is_not_found(error: &ClientError) -> bool {
    matches!(error, ClientError::Http { status: 404, .. })
}

/// Surface a permanently failed resumed stream once without echoing credentials or payloads.
fn emit_resume_diagnostic<W: Write + ?Sized>(resume: &mut resume::ResumeDriver, stderr: &mut W) {
    if let Some(diagnostic) = resume.take_diagnostic() {
        let _ = writeln!(
            stderr,
            "warning: {}",
            output::sanitize_terminal(&diagnostic)
        );
        let _ = stderr.flush();
    }
}

/// Sleep for the wait delay, but never past the whole-command deadline.
pub(super) async fn pause(deadline: Option<Instant>, delay: Duration) -> Result<(), CliError> {
    let Some(deadline) = deadline else {
        tokio::time::sleep(delay).await;
        return Ok(());
    };
    tokio::time::sleep_until(deadline_after(delay).min(deadline)).await;
    if Instant::now() >= deadline {
        Err(CliError::Timeout)
    } else {
        Ok(())
    }
}

/// Print one wait decision and translate its outcome into the CLI exit behavior.
pub(super) async fn finish_wait<W: Write>(
    result: Result<WatchDecision, CliError>,
    remaining_on_timeout: Vec<String>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let decision = match result {
        Ok(decision) => decision,
        Err(CliError::Timeout) => WatchDecision::timeout(remaining_on_timeout),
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

/// The bounded exponential delay the watch, resume, and MCP event loops use while the
/// stream is idle or failing. This is the same policy the Worker uses to reconnect.
pub(super) use worker_sdk::reconnect::Backoff;

/// The whole-command deadline for an optional `--timeout` in seconds.
pub(super) fn deadline(timeout_seconds: Option<u64>) -> Option<Instant> {
    timeout_seconds.map(|seconds| deadline_after(Duration::from_secs(seconds)))
}

/// A deadline `delay` from now.
pub(super) fn deadline_after(delay: Duration) -> Instant {
    Instant::now() + delay
}

/// Bound one polling read by the polling interval and the whole-command deadline,
/// whichever comes first.
pub(super) fn poll_end(deadline: Option<Instant>) -> Instant {
    let interval_end = deadline_after(TARGET_POLL_INTERVAL);
    match deadline {
        Some(deadline) => interval_end.min(deadline),
        None => interval_end,
    }
}

/// One poll of one target.
pub(super) enum Observation {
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
pub(super) enum Impossible {
    /// The exact input was durably rejected without starting work.
    Rejected(String),
    /// The Task became terminal without the requested start or settlement.
    Terminal(String),
}

impl Impossible {
    pub(super) fn reason(&self) -> &str {
        match self {
            Self::Rejected(reason) | Self::Terminal(reason) => reason,
        }
    }
}

/// Optional resumable Hub event-stream position carried by `watch`.
#[derive(Debug, Clone, Default)]
pub(super) struct EventCursor {
    pub after_event: Option<u64>,
    pub epoch: Option<String>,
}

impl EventCursor {
    pub(super) fn new(after_event: Option<u64>, epoch: Option<String>) -> Self {
        Self { after_event, epoch }
    }
}

/// How a wait decides that its requested condition was reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Terminal,
    Idle,
    Settled,
    Round(u32),
    Inbox,
    Any,
    Attention,
}

pub(super) async fn watch<W: Write, E: Write>(
    client: &NativeClient,
    command: Command,
    json: bool,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    let Command::Watch {
        limit,
        targets,
        until_idle,
        until_settled,
        until_inbox,
        until_any,
        until_attention,
        space,
        inbox_after,
        after_event,
        epoch,
        round,
        timeout_seconds,
    } = command
    else {
        return Err(CliError::Runtime(
            "internal error: non-watch command routed to watch execution".into(),
        ));
    };
    let target = if until_idle {
        Target::Idle
    } else if until_settled {
        Target::Settled
    } else if until_inbox {
        Target::Inbox
    } else if until_any {
        Target::Any
    } else if until_attention {
        Target::Attention
    } else if let Some(round) = round {
        Target::Round(round)
    } else {
        Target::Terminal
    };

    if targets.is_empty() {
        if until_attention {
            return attention::watch_attention(
                client,
                space,
                EventCursor::new(after_event, epoch),
                timeout_seconds,
                json,
                stdout,
                stderr,
            )
            .await;
        }
        if until_idle || until_settled || round.is_some() {
            return fleet::watch_fleet(
                client,
                target,
                EventCursor::new(after_event, epoch),
                timeout_seconds,
                json,
                stdout,
                stderr,
            )
            .await;
        }
        if until_inbox {
            return inbox_wait::watch_inbox(client, inbox_after, timeout_seconds, json, stdout)
                .await;
        }
        if until_any {
            return combined::watch_any(
                client,
                inbox_after,
                EventCursor::new(after_event, epoch),
                timeout_seconds,
                json,
                stdout,
                stderr,
            )
            .await;
        }
        return stream(client, limit, after_event, epoch, json, stdout).await;
    }
    targeted::watch(client, targets, target, timeout_seconds, json, stdout).await
}

/// Subscribe first and refresh authoritative state on every connection.
async fn stream<W: Write>(
    client: &NativeClient,
    limit: Option<usize>,
    after_event: Option<u64>,
    epoch: Option<String>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    if limit == Some(0) {
        return render_result(output::snapshot_line(
            stdout,
            &client.snapshot().await.map_err(runtime)?,
            json,
        ));
    }
    let mut emitted = 0usize;
    let mut backoff = Backoff::new();
    let mut cursor: Option<(u64, Option<String>)> = after_event.map(|seq| (seq, epoch));
    loop {
        let (after, epoch) = match &cursor {
            Some((seq, epoch)) => (Some(*seq), epoch.clone()),
            None => (None, None),
        };
        // Subscribe first. If the snapshot fails, discard the stream before backing off.
        let connect = async {
            let stream = client.open_events(after, epoch.as_deref()).await?;
            client.snapshot().await.map(|snapshot| (stream, snapshot))
        };
        let (mut stream, snapshot) = match connect.await {
            Ok(connection) => connection,
            Err(error) if error.is_retryable() => {
                tokio::time::sleep(backoff.next_delay()).await;
                continue;
            }
            Err(error) => return Err(runtime(error)),
        };
        render_result(output::snapshot_line(stdout, &snapshot, json))?;
        let mut delivered = false;
        loop {
            match stream.next().await {
                Some(Ok(event)) => {
                    if event.kind == protocol::EVENT_RESYNC_REQUIRED {
                        render_result(output::event_line(stdout, &event, json))?;
                        delivered = true;
                        emitted += 1;
                        if limit.is_some_and(|max| emitted >= max) {
                            return Ok(());
                        }
                        cursor = Some((event.event_seq, Some(event.epoch_id.clone())));
                        match client.snapshot().await {
                            Ok(snapshot) => {
                                render_result(output::snapshot_line(stdout, &snapshot, json))?;
                            }
                            Err(error) if error.is_retryable() => break,
                            Err(error) => return Err(runtime(error)),
                        }
                        continue;
                    }
                    if cursor
                        .as_ref()
                        .is_some_and(|(last, _)| event.event_seq <= *last)
                    {
                        continue;
                    }
                    render_result(output::event_line(stdout, &event, json))?;
                    cursor = Some((event.event_seq, Some(event.epoch_id.clone())));
                    delivered = true;
                    emitted += 1;
                    if limit.is_some_and(|max| emitted >= max) {
                        return Ok(());
                    }
                }
                Some(Err(error)) if error.is_retryable() => break,
                Some(Err(error)) => return Err(runtime(error)),
                None => break,
            }
        }
        // A stream that delivered events made progress; repeated empty ends keep backing off.
        if delivered {
            backoff.reset();
        }
        tokio::time::sleep(backoff.next_delay()).await;
    }
}
