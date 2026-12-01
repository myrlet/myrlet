//! `events watch`: a Snapshot line, then the resumable SSE stream, re-anchoring on expiry.

use std::io::Write;

use myrlet_client::ClientError;

use super::{render, runtime};
use crate::output;
use crate::CliError;

type NativeClient = myrlet_client::Client<myrlet_client::NativeTransport>;

pub(super) async fn watch<W: Write>(
    client: &NativeClient,
    cursor: Option<u64>,
    limit: Option<usize>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let mut snapshot = client.snapshot().await.map_err(runtime)?;
    render(output::snapshot_line(stdout, &snapshot, json))?;
    if limit == Some(0) {
        return Ok(());
    }
    let mut cursor = cursor.unwrap_or(snapshot.event_cursor);
    let mut emitted = 0usize;
    loop {
        let mut stream = match client.open_events(Some(cursor)).await {
            Ok(stream) => stream,
            Err(ClientError::CursorExpired) => {
                snapshot = client.snapshot().await.map_err(runtime)?;
                cursor = snapshot.event_cursor;
                render(output::snapshot_line(stdout, &snapshot, json))?;
                continue;
            }
            Err(error) => return Err(runtime(error)),
        };
        let mut expired = false;
        while let Some(item) = stream.next().await {
            match item {
                Ok(event) => {
                    render(output::event_line(stdout, &event, json))?;
                    emitted += 1;
                    if limit.is_some_and(|max| emitted >= max) {
                        return Ok(());
                    }
                }
                Err(ClientError::CursorExpired) => {
                    expired = true;
                    break;
                }
                Err(error) => return Err(runtime(error)),
            }
        }
        if !expired {
            return Ok(());
        }
        snapshot = client.snapshot().await.map_err(runtime)?;
        cursor = snapshot.event_cursor;
        render(output::snapshot_line(stdout, &snapshot, json))?;
    }
}
