//! `events watch`: a Snapshot line, then the resumable SSE stream, re-anchoring on expiry.

use std::io::Write;
use std::time::Duration;

use myrlet_client::ClientError;

use super::{render_result, runtime};
use crate::output;
use crate::CliError;

type NativeClient = myrlet_client::Client;

/// Delay before reopening the stream after it ends; doubles up to the cap.
const INITIAL_RECONNECT_BACKOFF: Duration = Duration::from_millis(500);
const MAX_RECONNECT_BACKOFF: Duration = Duration::from_secs(10);

pub(super) async fn watch<W: Write>(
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
    let mut backoff = INITIAL_RECONNECT_BACKOFF;
    loop {
        let mut stream = match client.open_events(Some(cursor)).await {
            Ok(stream) => stream,
            Err(ClientError::CursorExpired) => {
                snapshot = client.snapshot().await.map_err(runtime)?;
                cursor = snapshot.event_cursor;
                render_result(output::snapshot_line(stdout, &snapshot, json))?;
                backoff = INITIAL_RECONNECT_BACKOFF;
                continue;
            }
            Err(error) if error.is_retryable() => {
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(MAX_RECONNECT_BACKOFF);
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
            backoff = INITIAL_RECONNECT_BACKOFF;
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(MAX_RECONNECT_BACKOFF);
    }
}
