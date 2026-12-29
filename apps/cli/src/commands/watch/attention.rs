//! High-signal Owner attention wait behind `watch --until attention`.
//!
//! The wait polls four authoritative sources and wakes only on Owner-relevant signals:
//! Space Chat messages that explicitly mention `@owner` / `@admin`, new unread or
//! pending-decision Inbox messages, Tasks entering the `failed` terminal state, and
//! approved Workers going offline or new pending Workers waiting for approval. Routine
//! Task states/transitions and peer Space Chat handoffs are ignored.

use std::io::Write;

use client::Client;
use protocol::SpaceId;

use self::wait::wait_attention;
use super::resume::ResumeDriver;
use super::{finish_wait, EventCursor};
use crate::output::WatchDecision;
use crate::CliError;

mod failed;
mod resume;
mod state;
mod wait;

/// MCP waits start without a saved cursor and discard CLI diagnostics.
pub(crate) async fn decision(
    client: &Client,
    space: Option<SpaceId>,
    timeout_seconds: Option<u64>,
) -> Result<WatchDecision, CliError> {
    let cursor = EventCursor::default();
    run_attention(client, space, cursor, timeout_seconds, &mut std::io::sink()).await
}

async fn run_attention(
    client: &Client,
    space: Option<SpaceId>,
    cursor: EventCursor,
    timeout_seconds: Option<u64>,
    stderr: &mut dyn Write,
) -> Result<WatchDecision, CliError> {
    let deadline = super::deadline(timeout_seconds);
    let mut resume = ResumeDriver::spawn_attention(client, cursor.after_event, cursor.epoch);
    let result = wait_attention(client, space, deadline, &mut resume, stderr).await;
    super::emit_resume_diagnostic(&mut resume, stderr);
    let decision = match result {
        Ok(decision) => decision,
        Err(CliError::Timeout) => WatchDecision::timeout(Vec::new()),
        Err(error) => return Err(error),
    };
    Ok(resume.decorate(decision))
}

/// Attention wait: block until any high-signal Owner event is observed.
pub(super) async fn watch_attention<W: Write, E: Write>(
    client: &Client,
    space: Option<SpaceId>,
    cursor: EventCursor,
    timeout_seconds: Option<u64>,
    json: bool,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    let result = run_attention(client, space, cursor, timeout_seconds, stderr).await;
    finish_wait(result, Vec::new(), json, stdout).await
}
