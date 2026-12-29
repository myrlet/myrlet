//! Human-readable Markdown rendering for one Space export.

use std::fmt::Write as _;

use protocol::{LinkMetadata, RoundSummary, TaskRecord, Usage};

use super::Collected;

pub(super) fn render_markdown(collected: &Collected) -> String {
    let mut out = String::new();
    render_header(&mut out, collected);
    render_tasks(&mut out, collected);
    render_space_chat(&mut out, collected);
    render_inbox(&mut out, collected);
    out
}

fn render_header(out: &mut String, collected: &Collected) {
    let _ = writeln!(
        out,
        "# Space export: {} (`{}`)",
        collected.space.name,
        collected.space.id.as_str()
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "- Exported at (ms): {}", collected.exported_at_ms);
    let _ = writeln!(
        out,
        "- Since (ms): {}",
        collected
            .since_ms
            .map_or_else(|| "beginning".to_string(), |since| since.to_string())
    );
    let _ = writeln!(
        out,
        "- Tasks: {}, Rounds: {}, Links: {}, Space Chat messages: {}, Inbox summaries: {}",
        collected.tasks.len(),
        collected.rounds.len(),
        collected.links.len(),
        collected.messages.len(),
        collected.inbox.len()
    );

    let _ = writeln!(out, "\n## Tasks");
    if collected.tasks.is_empty() {
        let _ = writeln!(out, "\n_No Tasks._");
    }
}

fn render_tasks(out: &mut String, collected: &Collected) {
    for task in &collected.tasks {
        render_task(out, collected, task);
    }
}

fn render_task(out: &mut String, collected: &Collected, task: &TaskRecord) {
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

    render_rounds(out, collected, task);
    render_links(out, collected, task);

    if let Some(result) = &task.deliverable.result {
        let _ = writeln!(out, "\nResult (SHA-256 `{}`):\n", result.sha256);
        let _ = writeln!(out, "{}", result.markdown);
    }
}

fn render_rounds(out: &mut String, collected: &Collected, task: &TaskRecord) {
    let task_rounds: Vec<&RoundSummary> = collected
        .rounds
        .iter()
        .filter(|(task_id, _)| task_id == &task.id)
        .map(|(_, round)| round)
        .collect();
    if task_rounds.is_empty() {
        return;
    }
    let _ = writeln!(
        out,
        "\n| Round | Started (ms) | Ended (ms) | Reason | Usage |"
    );
    let _ = writeln!(out, "| --- | --- | --- | --- | --- |");
    for round in task_rounds {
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
}

fn render_links(out: &mut String, collected: &Collected, task: &TaskRecord) {
    let task_links: Vec<&LinkMetadata> = collected
        .links
        .iter()
        .filter(|(task_id, _)| task_id == &task.id)
        .map(|(_, link)| link)
        .collect();
    if task_links.is_empty() {
        return;
    }
    let _ = writeln!(out, "\nLinks:");
    for link in task_links {
        let label = link.title.as_deref().unwrap_or(link.url.as_str());
        let _ = writeln!(out, "- [{label}]({}) (`{}`)", link.url, link.id);
    }
}

fn render_space_chat(out: &mut String, collected: &Collected) {
    let _ = writeln!(out, "\n## Space Chat");
    if collected.messages.is_empty() {
        let _ = writeln!(out, "\n_No Space Chat messages._");
    }
    for message in &collected.messages {
        let sender = match message.sender_kind {
            protocol::MessageSenderKind::Task => "task",
            protocol::MessageSenderKind::Owner => "owner",
            protocol::MessageSenderKind::Admin => "admin",
        };
        let _ = writeln!(
            out,
            "\n- `{}` ({}, {}): {}",
            message.id, sender, message.created_at_ms, message.markdown
        );
    }
}

fn render_inbox(out: &mut String, collected: &Collected) {
    let _ = writeln!(out, "\n## Inbox summary");
    if collected.inbox.is_empty() {
        let _ = writeln!(out, "\n_No Inbox summary rows._");
    } else {
        let _ = writeln!(out, "\n| Task | Pending decisions | Unread notices |");
        let _ = writeln!(out, "| --- | --- | --- |");
        for row in &collected.inbox {
            let _ = writeln!(
                out,
                "| `{}` | {} | {} |",
                row.task_id.as_str(),
                row.pending_decision_count,
                row.unread_notice_count
            );
        }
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
