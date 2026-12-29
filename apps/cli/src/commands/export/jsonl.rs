//! JSONL record rendering for one Space export.

use std::fmt::Write as _;

use protocol::{LinkMetadata, RoundSummary, Space, SpaceMessage, TaskId, TaskRecord};
use serde::Serialize;

use super::Collected;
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
}

pub(super) fn render_jsonl(collected: &Collected) -> Result<String, CliError> {
    let mut output = String::new();
    push_line(
        &mut output,
        &HeaderLine {
            kind: "header",
            space_id: collected.space.id.as_str(),
            since_ms: collected.since_ms,
            exported_at_ms: collected.exported_at_ms,
        },
    )?;
    push_line(
        &mut output,
        &SpaceLine {
            kind: "space",
            space: &collected.space,
        },
    )?;
    for task in &collected.tasks {
        push_line(&mut output, &TaskLine { kind: "task", task })?;
    }
    for (task_id, round) in &collected.rounds {
        push_line(
            &mut output,
            &RoundLine {
                kind: "round",
                task_id,
                round,
            },
        )?;
    }
    for (task_id, link) in &collected.links {
        push_line(
            &mut output,
            &LinkLine {
                kind: "link",
                task_id,
                link,
            },
        )?;
    }
    for message in &collected.messages {
        push_line(
            &mut output,
            &SpaceChatLine {
                kind: "spaceChatMessage",
                message,
            },
        )?;
    }
    for row in &collected.inbox {
        push_line(
            &mut output,
            &InboxSummaryLine {
                kind: "inboxSummary",
                task_id: &row.task_id,
                pending_decision_count: row.pending_decision_count,
                unread_notice_count: row.unread_notice_count,
            },
        )?;
    }
    Ok(output)
}

fn push_line<T: Serialize>(output: &mut String, value: &T) -> Result<(), CliError> {
    let line = serde_json::to_string(value)
        .map_err(|error| CliError::Runtime(format!("failed to encode JSONL: {error}")))?;
    let _ = writeln!(output, "{line}");
    Ok(())
}
