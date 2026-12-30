//! Incremental JSONL record rendering for one Space export.

use client::Client;
use protocol::{
    InboxTaskSummary, LinkMetadata, RoundSummary, Space, SpaceId, SpaceMessage, TaskId, TaskRecord,
};
use serde::Serialize;

use super::collect::{self, Counts, ExportSink, NoticeOrigins};
use super::spool::Spool;
use super::ExportFile;
use crate::CliError;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HeaderLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    space_id: &'a str,
    since_ms: Option<i64>,
    exported_at_ms: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SpaceLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    space: &'a Space,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TaskLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    task: &'a TaskRecord,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RoundLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    task_id: &'a TaskId,
    round: &'a RoundSummary,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LinkLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    task_id: &'a TaskId,
    link: &'a LinkMetadata,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SpaceChatLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    message: &'a SpaceMessage,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InboxSummaryLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    task_id: &'a TaskId,
    pending_decision_count: u64,
    unread_notice_count: u64,
    unread_notice_counts_by_origin: NoticeOrigins,
}

pub(super) async fn write(
    client: &Client,
    space_id: &SpaceId,
    since_ms: Option<i64>,
    output: &mut ExportFile,
) -> Result<Counts, CliError> {
    let mut sink = JsonlSink::new(output)?;
    collect::stream(client, space_id, since_ms, &mut sink).await
}

struct JsonlSink<'a> {
    output: &'a mut ExportFile,
    rounds: Spool,
    links: Spool,
    messages: Spool,
}

impl<'a> JsonlSink<'a> {
    fn new(output: &'a mut ExportFile) -> Result<Self, CliError> {
        let rounds = output.spool()?;
        let links = output.spool()?;
        let messages = output.spool()?;
        Ok(Self {
            output,
            rounds,
            links,
            messages,
        })
    }

    fn write_line<T: Serialize>(&mut self, value: &T) -> Result<(), CliError> {
        let line = encode_line(value)?;
        self.output.write_bytes(&line)
    }
}

impl ExportSink for JsonlSink<'_> {
    fn start(
        &mut self,
        space: &Space,
        since_ms: Option<i64>,
        exported_at_ms: i64,
    ) -> Result<(), CliError> {
        self.write_line(&HeaderLine {
            kind: "header",
            space_id: space.id.as_str(),
            since_ms,
            exported_at_ms,
        })?;
        self.write_line(&SpaceLine {
            kind: "space",
            space,
        })
    }

    fn task(&mut self, task: &TaskRecord) -> Result<(), CliError> {
        self.write_line(&TaskLine { kind: "task", task })?;
        for link in &task.deliverable.links {
            let line = encode_line(&LinkLine {
                kind: "link",
                task_id: &task.id,
                link,
            })?;
            push_record(&mut self.links, self.output, &line)?;
        }
        Ok(())
    }

    fn rounds(&mut self, task_id: &TaskId, rounds: &[RoundSummary]) -> Result<(), CliError> {
        for round in rounds {
            let line = encode_line(&RoundLine {
                kind: "round",
                task_id,
                round,
            })?;
            push_record(&mut self.rounds, self.output, &line)?;
        }
        Ok(())
    }

    fn task_done(&mut self, _task: &TaskRecord) -> Result<(), CliError> {
        Ok(())
    }

    fn tasks_done(&mut self) -> Result<(), CliError> {
        copy_records(&mut self.rounds, self.output, false)?;
        copy_records(&mut self.links, self.output, false)
    }

    fn message(&mut self, message: &SpaceMessage) -> Result<(), CliError> {
        let line = encode_line(&SpaceChatLine {
            kind: "spaceChatMessage",
            message,
        })?;
        push_record(&mut self.messages, self.output, &line)
    }

    fn messages_done(&mut self) -> Result<(), CliError> {
        copy_records(&mut self.messages, self.output, true)
    }

    fn inbox(&mut self, row: &InboxTaskSummary, origins: NoticeOrigins) -> Result<(), CliError> {
        self.write_line(&InboxSummaryLine {
            kind: "inboxSummary",
            task_id: &row.task_id,
            pending_decision_count: row.pending_decision_count,
            unread_notice_count: row.unread_notice_count,
            unread_notice_counts_by_origin: origins,
        })
    }

    fn finish(&mut self, _counts: &Counts) -> Result<(), CliError> {
        Ok(())
    }
}

fn encode_line<T: Serialize>(value: &T) -> Result<Vec<u8>, CliError> {
    let mut line = serde_json::to_vec(value)
        .map_err(|error| CliError::Runtime(format!("failed to encode JSONL: {error}")))?;
    line.push(b'\n');
    Ok(line)
}

fn push_record(spool: &mut Spool, output: &ExportFile, bytes: &[u8]) -> Result<(), CliError> {
    spool.push(bytes).map_err(|error| output.error(error))
}

fn copy_records(
    spool: &mut Spool,
    output: &mut ExportFile,
    reversed: bool,
) -> Result<(), CliError> {
    let result = if reversed {
        spool.copy_reversed(&mut *output)
    } else {
        spool.copy_forward(&mut *output)
    };
    result.map_err(|error| output.error(error))
}
