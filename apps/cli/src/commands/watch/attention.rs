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
use super::EventCursor;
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
    let mut resume = ResumeDriver::spawn_attention(client, None, None);
    let mut decision = run_attention(
        client,
        space,
        super::deadline(timeout_seconds),
        &mut resume,
        &mut std::io::sink(),
    )
    .await?;
    if resume.inbox_tail.is_some() {
        decision.inbox_cursor = None;
    }
    Ok(resume.decorate(decision))
}

async fn run_attention(
    client: &Client,
    space: Option<SpaceId>,
    deadline: Option<tokio::time::Instant>,
    resume: &mut ResumeDriver,
    stderr: &mut dyn Write,
) -> Result<WatchDecision, CliError> {
    let result = wait_attention(client, space, deadline, resume, stderr).await;
    super::emit_resume_diagnostic(resume, stderr);
    Ok(match result {
        Ok(decision) => decision,
        Err(CliError::Timeout) => WatchDecision::timeout(Vec::new()),
        Err(error) => return Err(error),
    })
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
    let deadline = super::deadline(timeout_seconds);
    let mut resume = ResumeDriver::spawn_attention(client, cursor.after_event, cursor.epoch);
    let decision = run_attention(client, space, deadline, &mut resume, stderr).await?;
    resume
        .finish_cli(client, deadline, decision, json, stdout)
        .await
}
