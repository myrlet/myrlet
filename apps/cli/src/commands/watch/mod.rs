//! `watch`: the global Snapshot/SSE stream, or a targeted wait for named Tasks.

use std::io::Write;
use std::time::Duration;

use client::ClientError;

use super::{render_result, runtime};
use crate::output;
use crate::CliError;

mod targeted;

type NativeClient = client::Client;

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

/// One parsed `watch`: either the global stream or a named-target wait.
pub(super) struct Request {
    pub cursor: Option<u64>,
    pub limit: Option<usize>,
    pub targets: Vec<String>,
    pub timeout_seconds: Option<u64>,
}

pub(super) async fn watch<W: Write>(
    client: &NativeClient,
    request: Request,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    if request.targets.is_empty() {
        return stream(client, request.cursor, request.limit, json, stdout).await;
    }
    targeted::watch(
        client,
        request.targets,
        request.timeout_seconds,
        json,
        stdout,
    )
    .await
}

/// Print a Snapshot line, then follow the resumable SSE stream, re-anchoring on expiry.
async fn stream<W: Write>(
    client: &NativeClient,
    cursor: Option<u64>,
    limit: Option<usize>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let mut snapshot = client.snapshot().await.map_err(runtime)?;
    render_result(output::snapshot_line(stdout, &snapshot, json))?;
    if limit == Some(0) {
        return Ok(());
    }
    let mut cursor = cursor.unwrap_or(snapshot.event_cursor);
    let mut emitted = 0usize;
    let mut backoff = Backoff::new();
    loop {
        let mut stream = match client.open_events(Some(cursor)).await {
            Ok(stream) => stream,
            Err(ClientError::CursorExpired) => {
                snapshot = client.snapshot().await.map_err(runtime)?;
                cursor = snapshot.event_cursor;
                render_result(output::snapshot_line(stdout, &snapshot, json))?;
                backoff.reset();
                continue;
            }
            Err(error) if error.is_retryable() => {
                tokio::time::sleep(backoff.take()).await;
                continue;
            }
            Err(error) => return Err(runtime(error)),
        };
        let mut delivered = false;
        loop {
            match stream.next().await {
                Some(Ok(event)) => {
                    render_result(output::event_line(stdout, &event, json))?;
                    cursor = event.seq;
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
