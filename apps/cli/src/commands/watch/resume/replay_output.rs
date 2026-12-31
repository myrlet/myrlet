//! Stream a large Inbox replay as one CLI decision. Only the final fields (including
//! both cursors) depend on whether the last page was reached before the deadline.

use std::io::{self, Write};

use client::Client;
use tokio::time::Instant;

use super::super::{finish_wait, pause, Backoff};
use super::{InboxScanStep, ResumeDriver};
use crate::output::{self, WatchDecision, WatchInboxMessage};
use crate::CliError;

impl ResumeDriver {
    pub(crate) async fn finish_cli<W: Write>(
        &mut self,
        client: &Client,
        deadline: Option<Instant>,
        mut decision: WatchDecision,
        json: bool,
        out: &mut W,
    ) -> Result<(), CliError> {
        let Some(mut scan) = self.inbox_tail.take() else {
            return finish_wait(Ok(self.decorate(decision)), Vec::new(), json, out).await;
        };

        let newest = super::newest_inbox_cursor(&decision.messages);
        decision.inbox_cursor = scan.original_cursor();
        let mut first = true;
        let mut write_batch = |messages: &[WatchInboxMessage]| -> io::Result<()> {
            for message in messages {
                if json {
                    out.write_all(if first { br#"{"messages":["# } else { b"," })?;
                    serde_json::to_writer(&mut *out, message)?;
                } else {
                    let prefix = if first { "messages: " } else { ", " };
                    write!(
                        out,
                        "{prefix}{} at {}",
                        output::sanitize_terminal(&message.id),
                        message.created_at_ms
                    )?;
                }
                first = false;
            }
            Ok(())
        };
        let io_error = |error: io::Error| CliError::Runtime(error.to_string());
        write_batch(&decision.messages).map_err(io_error)?;
        decision.messages = Vec::new();

        let mut backoff = Backoff::new();
        let result = loop {
            match scan.next_step(client, deadline).await {
                Ok(InboxScanStep::Batch(batch)) => write_batch(&batch).map_err(io_error)?,
                Ok(InboxScanStep::Complete(batch)) => {
                    write_batch(&batch).map_err(io_error)?;
                    self.resolve();
                    decision.inbox_cursor = newest;
                    break Ok(());
                }
                Ok(InboxScanStep::Progress) => {}
                Ok(InboxScanStep::Paused) => tokio::task::yield_now().await,
                Ok(InboxScanStep::Retry) => {
                    if pause(deadline, backoff.next_delay()).await.is_ok() {
                        continue;
                    }
                    break Ok(());
                }
                Ok(InboxScanStep::TimedOut) => break Ok(()),
                Err(error) => break Err(error),
            }
            backoff.reset();
        };
        // An interrupted batch still contains proven matches. Keep the original cursors.
        write_batch(scan.messages()).map_err(io_error)?;
        let decision = self.decorate(decision);
        if json {
            // The empty messages field is omitted by WatchDecision's serializer.
            let fields =
                serde_json::to_string(&decision).map_err(|e| CliError::Runtime(e.to_string()))?;
            writeln!(out, "],{}", &fields[1..]).map_err(io_error)?;
        } else {
            writeln!(out).map_err(io_error)?;
            output::watch_decision(out, &decision, false).map_err(io_error)?;
        }
        result
    }
}
