//! `watch`: the global Snapshot/SSE stream, or one of its blocking waits.

use std::io::Write;
use std::time::Duration;

use client::ClientError;
use tokio::time::Instant;

use super::{render_result, runtime};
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
    tokio::time::sleep_until((Instant::now() + delay).min(deadline)).await;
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

/// Delay before reopening the stream after it ends; doubles up to the cap.
pub(super) const INITIAL_RECONNECT_BACKOFF: Duration = Duration::from_millis(500);
pub(super) const MAX_RECONNECT_BACKOFF: Duration = Duration::from_secs(10);

/// The bounded exponential delay both watch loops use while the stream is idle or failing.
pub(super) struct Backoff {
    next: Duration,
}

impl Backoff {
    pub(super) fn new() -> Self {
        Self {
            next: INITIAL_RECONNECT_BACKOFF,
        }
    }

    /// Return the current delay and double it up to the cap for the next call.
    pub(super) fn take(&mut self) -> Duration {
        let delay = self.next;
        self.next = (self.next * 2).min(MAX_RECONNECT_BACKOFF);
        delay
    }

    /// Return to the initial delay after the stream made progress.
    pub(super) fn reset(&mut self) {
        self.next = INITIAL_RECONNECT_BACKOFF;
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
    /// The read cannot prove the condition (for example, a one-hop related summary).
    Unavailable(String),
}

impl Impossible {
    pub(super) fn reason(&self) -> &str {
        match self {
            Self::Rejected(reason) | Self::Terminal(reason) | Self::Unavailable(reason) => reason,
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

/// One parsed `watch`: either the global stream or a blocking wait.
pub(super) struct Request {
    pub limit: Option<usize>,
    pub targets: Vec<String>,
    /// Wait for the current actionable Idle instead of a terminal state.
    pub until_idle: bool,
    /// Wait for any Task to settle a new Round after the wait begins.
    pub until_settled: bool,
    /// Wait for a new Inbox message.
    pub until_inbox: bool,
    /// Wait for either a new Round settlement on the fleet or a new Inbox message.
    pub until_any: bool,
    /// Wait for high-signal Owner attention signals only.
    pub until_attention: bool,
    /// Space whose Space Chat mentions attention polling tracks; absent polls all Spaces.
    pub space: Option<protocol::SpaceId>,
    /// Inbox cursor to wait after; absent establishes the wait's own baseline.
    pub inbox_after: Option<protocol::InboxCursor>,
    /// Resume the Hub event stream after this previously observed eventSeq.
    pub after_event: Option<u64>,
    /// Previously observed event-stream epochId paired with `after_event`.
    pub epoch: Option<String>,
    /// Wait for this Round to be durably settled.
    pub round: Option<u32>,
    pub timeout_seconds: Option<u64>,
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

impl Target {
    fn from_request(request: &Request) -> Self {
        if request.until_idle {
            Self::Idle
        } else if request.until_settled {
            Self::Settled
        } else if request.until_inbox {
            Self::Inbox
        } else if request.until_any {
            Self::Any
        } else if request.until_attention {
            Self::Attention
        } else if let Some(round) = request.round {
            Self::Round(round)
        } else {
            Self::Terminal
        }
    }
}

pub(super) async fn watch<W: Write, E: Write>(
    client: &NativeClient,
    request: Request,
    json: bool,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    if request.targets.is_empty() {
        if request.until_attention {
            return attention::watch_attention(
                client,
                request.space,
                EventCursor::new(request.after_event, request.epoch),
                request.timeout_seconds,
                json,
                stdout,
                stderr,
            )
            .await;
        }
        if request.until_idle || request.until_settled || request.round.is_some() {
            let target = Target::from_request(&request);
            return fleet::watch_fleet(
                client,
                target,
                EventCursor::new(request.after_event, request.epoch),
                request.timeout_seconds,
                json,
                stdout,
                stderr,
            )
            .await;
        }
        if request.until_inbox {
            return inbox_wait::watch_inbox(
                client,
                request.inbox_after,
                request.timeout_seconds,
                json,
                stdout,
            )
            .await;
        }
        if request.until_any {
            return combined::watch_any(
                client,
                request.inbox_after,
                EventCursor::new(request.after_event, request.epoch),
                request.timeout_seconds,
                json,
                stdout,
                stderr,
            )
            .await;
        }
        return stream(
            client,
            request.limit,
            request.after_event,
            request.epoch,
            json,
            stdout,
        )
        .await;
    }
    let target = Target::from_request(&request);
    targeted::watch(
        client,
        request.targets,
        target,
        request.timeout_seconds,
        json,
        stdout,
    )
    .await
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
                tokio::time::sleep(backoff.take()).await;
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
        tokio::time::sleep(backoff.take()).await;
    }
}
