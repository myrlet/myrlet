//! Incremental Markdown rendering for one Space export.

use std::fmt::Write as _;

use client::Client;
use protocol::{
    InboxTaskSummary, LinkMetadata, RoundSummary, Space, SpaceId, SpaceMessage, TaskRecord, Usage,
};

use super::collect::{self, Counts, ExportSink, NoticeOrigins};
use super::spool::Spool;
use super::ExportFile;
use crate::CliError;

pub(super) async fn write(
    client: &Client,
    space_id: &SpaceId,
    since_ms: Option<i64>,
    output: &mut ExportFile,
) -> Result<Counts, CliError> {
    let mut sink = MarkdownSink::new(output)?;
    collect::stream(client, space_id, since_ms, &mut sink).await
}

struct MarkdownSink<'a> {
    output: &'a mut ExportFile,
    space_name: String,
    space_id: String,
    since_ms: Option<i64>,
    exported_at_ms: i64,
    body: Spool,
    messages: Spool,
    rounds_started: bool,
    inbox_started: bool,
}

impl<'a> MarkdownSink<'a> {
    fn new(output: &'a mut ExportFile) -> Result<Self, CliError> {
        let body = output.spool()?;
        let messages = output.spool()?;
        Ok(Self {
            output,
            space_name: String::new(),
            space_id: String::new(),
            since_ms: None,
            exported_at_ms: 0,
            body,
            messages,
            rounds_started: false,
            inbox_started: false,
        })
    }

    fn push_body(&mut self, bytes: &[u8]) -> Result<(), CliError> {
        self.body
            .push(bytes)
            .map_err(|error| self.output.error(error))
    }
}

impl ExportSink for MarkdownSink<'_> {
    fn start(
        &mut self,
        space: &Space,
        since_ms: Option<i64>,
        exported_at_ms: i64,
    ) -> Result<(), CliError> {
        self.space_name.clone_from(&space.name);
        self.space_id = space.id.as_str().to_owned();
        self.since_ms = since_ms;
        self.exported_at_ms = exported_at_ms;
        Ok(())
    }

    fn task(&mut self, task: &TaskRecord) -> Result<(), CliError> {
        let mut out = String::new();
        render_task_header(&mut out, task);
        self.rounds_started = false;
        self.push_body(out.as_bytes())
    }

    fn rounds(
        &mut self,
        _task_id: &protocol::TaskId,
        rounds: &[RoundSummary],
    ) -> Result<(), CliError> {
        if rounds.is_empty() {
            return Ok(());
        }
        let mut out = String::new();
        if !self.rounds_started {
            out.push_str("\n| Round | Started (ms) | Ended (ms) | Reason | Usage |\n");
            out.push_str("| --- | --- | --- | --- | --- |\n");
            self.rounds_started = true;
        }
        for round in rounds {
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} | {} |",
                round.number,
                round.started_at_ms,
                round
                    .ended_at_ms
                    .map_or_else(|| "open".to_string(), |ended| ended.to_string()),
                round.reason.map_or("open", |reason| reason.as_str()),
                format_usage(round.usage.as_ref())
            );
        }
        self.push_body(out.as_bytes())
    }

    fn task_done(&mut self, task: &TaskRecord) -> Result<(), CliError> {
        let mut out = String::new();
        render_task_tail(&mut out, task);
        self.push_body(out.as_bytes())
    }

    fn message(&mut self, message: &SpaceMessage) -> Result<(), CliError> {
        let sender = match message.sender_kind {
            protocol::MessageSenderKind::Task => "task",
            protocol::MessageSenderKind::Owner => "owner",
            protocol::MessageSenderKind::Admin => "admin",
        };
        let mut out = String::new();
        let _ = writeln!(
            out,
            "\n- `{}` ({}, {}): {}",
            message.id, sender, message.created_at_ms, message.markdown
        );
        self.messages
            .push(out.as_bytes())
            .map_err(|error| self.output.error(error))
    }

    fn messages_done(&mut self) -> Result<(), CliError> {
        let mut header = String::from("\n## Space Chat\n");
        if self.messages.record_count() == 0 {
            header.push_str("\n_No Space Chat messages._\n");
            self.push_body(header.as_bytes())?;
        } else {
            self.push_body(header.as_bytes())?;
            let result = self.messages.copy_reversed(&mut self.body);
            result.map_err(|error| self.output.error(error))?;
        }
        Ok(())
    }

    fn inbox(&mut self, row: &InboxTaskSummary, origins: NoticeOrigins) -> Result<(), CliError> {
        let mut out = String::new();
        if !self.inbox_started {
            out.push_str(
                "\n## Inbox summary\n\n| Task | Pending decisions | Unread notices | From Space Chat | Unknown origin |\n| --- | --- | --- | --- | --- |\n",
            );
            self.inbox_started = true;
        }
        let _ = writeln!(
            out,
            "| `{}` | {} | {} | {} | {} |",
            row.task_id.as_str(),
            row.pending_decision_count,
            row.unread_notice_count,
            origins.space_chat,
            origins.unknown
        );
        self.push_body(out.as_bytes())
    }

    fn finish(&mut self, counts: &Counts) -> Result<(), CliError> {
        if !self.inbox_started {
            self.push_body(b"\n## Inbox summary\n\n_No Inbox summary rows._\n")?;
        }
        let mut header = String::new();
        let _ = writeln!(
            header,
            "# Space export: {} (`{}`)",
            self.space_name, self.space_id
        );
        let _ = writeln!(header);
        let _ = writeln!(header, "- Exported at (ms): {}", self.exported_at_ms);
        let _ = writeln!(
            header,
            "- Since (ms): {}",
            self.since_ms
                .map_or_else(|| "beginning".to_string(), |since| since.to_string())
        );
        let _ = writeln!(
            header,
            "- Tasks: {}, Rounds: {}, Links: {}, Space Chat messages: {}, Inbox summaries: {}",
            counts.tasks, counts.rounds, counts.links, counts.messages, counts.inbox
        );
        let _ = writeln!(header, "\n## Tasks");
        if counts.tasks == 0 {
            let _ = writeln!(header, "\n_No Tasks._");
        }
        self.output.write_bytes(header.as_bytes())?;
        let result = self.body.copy_forward(&mut *self.output);
        result.map_err(|error| self.output.error(error))?;
        Ok(())
    }
}

fn render_task_header(out: &mut String, task: &TaskRecord) {
    let title = &task.task.title;
    let _ = writeln!(out, "\n### `{}` — {title}", task.id.as_str());
    let _ = writeln!(out, "- Status: `{}`", task.status.as_str());
    let _ = writeln!(out, "- Created at (ms): {}", task.created_at_ms);
    let _ = writeln!(out, "- Updated at (ms): {}", task.updated_at_ms);
    if let Some(finished) = task.finished_at_ms {
        let _ = writeln!(out, "- Finished at (ms): {finished}");
    }
    let _ = writeln!(
        out,
        "- Rounds: {} observed, {} settled",
        task.rounds.observed, task.rounds.settled
    );
    let _ = writeln!(out, "- Usage: {}", format_usage(task.rounds.usage.as_ref()));
}

fn render_task_tail(out: &mut String, task: &TaskRecord) {
    render_links(out, &task.deliverable.links);

    if let Some(result) = &task.deliverable.result {
        let _ = writeln!(out, "\nResult (SHA-256 `{}`):\n", result.sha256);
        let _ = writeln!(out, "{}", result.markdown);
    }
}

fn render_links(out: &mut String, links: &[LinkMetadata]) {
    if links.is_empty() {
        return;
    }
    let _ = writeln!(out, "\nLinks:");
    for link in links {
        let label = link.title.as_deref().unwrap_or(link.url.as_str());
        let _ = writeln!(out, "- [{label}]({}) (`{}`)", link.url, link.id);
    }
}

fn format_usage(usage: Option<&Usage>) -> String {
    let Some(usage) = usage else {
        return "unreported".to_string();
    };
    let field =
        |value: Option<u64>| value.map_or_else(|| "unknown".to_string(), |value| value.to_string());
    format!(
        "input={}, output={}, cacheRead={}, cacheWrite={}, reasoning={}",
        field(usage.input_tokens),
        field(usage.output_tokens),
        field(usage.cache_read_tokens),
        field(usage.cache_write_tokens),
        field(usage.reasoning_tokens)
    )
}
