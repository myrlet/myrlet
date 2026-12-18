//! Execution of Space Chat post/list commands.

use std::io::Write;

use client::Client;
use protocol::{MessageDelivery, SpaceMessage, SpaceMessagePage};

use super::{new_key, render, runtime, runtime_idempotent};
use crate::args::{ChatCommand, ChatListCommand, ChatPostCommand};
use crate::output::sanitize_terminal;
use crate::CliError;

fn delivery_line(delivery: &MessageDelivery) -> String {
    match &delivery.request_id {
        Some(request_id) => format!(
            "{} -> {} ({})",
            delivery.target,
            serde_json::to_value(delivery.outcome)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default(),
            request_id
        ),
        None => format!(
            "{} -> {}",
            delivery.target,
            serde_json::to_value(delivery.outcome)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default()
        ),
    }
}

/// Render one Space Chat message, writing nothing else to stdout.
pub(super) fn render_message<W: Write>(
    out: &mut W,
    message: &SpaceMessage,
    json: bool,
) -> Result<(), CliError> {
    render(out, message, json, |out| {
        writeln!(
            out,
            "Space: {}",
            sanitize_terminal(message.space_id.as_str())
        )?;
        writeln!(out, "Message: message:{}", sanitize_terminal(&message.id))?;
        writeln!(out, "SenderKind: {:?}", message.sender_kind)?;
        if let Some(task_id) = &message.task_id {
            writeln!(out, "FromTask: {task_id}")?;
        }
        if let Some(worker_id) = &message.sender_worker_id {
            writeln!(out, "SenderWorkerId: {worker_id}")?;
        }
        writeln!(out, "CreatedAtMs: {}", message.created_at_ms)?;
        writeln!(out, "InInbox: {}", message.in_inbox)?;
        if message.mentions.is_empty() {
            writeln!(out, "Mentions: none")?;
        } else {
            writeln!(
                out,
                "Mentions: {}",
                message
                    .mentions
                    .iter()
                    .map(|mention| sanitize_terminal(mention))
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
        }
        if message.deliveries.is_empty() {
            writeln!(out, "Deliveries: none")?;
        } else {
            for delivery in &message.deliveries {
                writeln!(
                    out,
                    "Delivery: {}",
                    sanitize_terminal(&delivery_line(delivery))
                )?;
            }
        }
        writeln!(out, "\n{}", sanitize_terminal(&message.markdown))
    })
}

fn list<W: Write>(out: &mut W, page: &SpaceMessagePage, json: bool) -> Result<(), CliError> {
    render(out, page, json, |out| {
        for message in &page.messages {
            let preview: String = message
                .markdown
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(80)
                .collect();
            writeln!(
                out,
                "message:{}  {:?}  InInbox: {}  {}",
                sanitize_terminal(&message.id),
                message.sender_kind,
                message.in_inbox,
                sanitize_terminal(&preview)
            )?;
        }
        if let Some(cursor) = &page.next_cursor {
            writeln!(out, "NextCursor: {}", sanitize_terminal(cursor))?;
        }
        Ok(())
    })
}

pub(super) async fn execute<W: Write>(
    client: &Client,
    command: ChatCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        ChatCommand::Post(ChatPostCommand {
            space_id,
            request,
            idempotency_key,
        }) => {
            let key = idempotency_key.unwrap_or_else(new_key);
            let message = client
                .create_space_message(&key, &space_id, &request)
                .await
                .map_err(|error| runtime_idempotent(error, &key))?;
            render_message(stdout, &message, json)
        }
        ChatCommand::List(ChatListCommand {
            space_id,
            limit,
            before,
        }) => {
            let before = before.map(|cursor| cursor.encode());
            let page = client
                .list_space_messages(&space_id, limit, before.as_deref())
                .await
                .map_err(runtime)?;
            list(stdout, &page, json)
        }
    }
}
