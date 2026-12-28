//! Activity timeline rendering for the `tasks` command family.

use std::io::{self, Write};

use protocol::{ActivityItem, ActivityPage};

use super::super::{label, sanitize_terminal};

/// Print one page of a Task's Activity timeline, ordered by `seq`.
pub fn task_activity<W: Write>(out: &mut W, page: &ActivityPage) -> io::Result<()> {
    writeln!(out, "Task: {}", page.task_id)?;
    for item in &page.items {
        activity_item(out, item)?;
    }
    match page.next_seq {
        Some(next) => writeln!(out, "nextSeq: {next} (truncated: {})", page.truncated),
        None => writeln!(out, "truncated: {}", page.truncated),
    }
}

fn activity_item<W: Write>(out: &mut W, item: &ActivityItem) -> io::Result<()> {
    use protocol::ActivityData;
    let seq = item.seq;
    let provenance = item
        .round_number
        .map(|round| format!(" round={round}"))
        .unwrap_or_default();
    let error = |value: Option<bool>| match value {
        Some(true) => "true".to_owned(),
        Some(false) => "false".to_owned(),
        None => "unknown".to_owned(),
    };
    match &item.data {
        ActivityData::Lifecycle(data) => writeln!(
            out,
            "  [{seq}]{provenance} lifecycle {} {} stop={}",
            label(&data.scope),
            label(&data.phase),
            data.stop_reason
                .as_deref()
                .map_or("unknown".to_owned(), |reason| { sanitize_terminal(reason) })
        ),
        ActivityData::Message(data) => writeln!(
            out,
            "  [{seq}]{provenance} message {} {} {}",
            label(&data.role),
            label(&data.status),
            sanitize_terminal(&data.text)
        ),
        ActivityData::Reasoning(data) => writeln!(
            out,
            "  [{seq}]{provenance} reasoning {} summary={}",
            label(&data.status),
            sanitize_terminal(data.display_summary.as_deref().unwrap_or("none"))
        ),
        ActivityData::ToolCall(data) => writeln!(
            out,
            "  [{seq}]{provenance} toolCall {} {} error={} progress={}",
            label(&data.status),
            sanitize_terminal(&data.name),
            error(data.is_error),
            data.progress.is_some()
        ),
        ActivityData::BackgroundTask(data) => writeln!(
            out,
            "  [{seq}]{provenance} backgroundTask {} {} status={}",
            sanitize_terminal(&data.task_id),
            label(&data.status),
            sanitize_terminal(data.reported_status.as_deref().unwrap_or("unknown"))
        ),
        ActivityData::Notification(data) => match data.url.as_deref() {
            Some(url) => writeln!(
                out,
                "  [{seq}]{provenance} notification {} {}",
                sanitize_terminal(&data.text),
                sanitize_terminal(url)
            ),
            None => writeln!(
                out,
                "  [{seq}]{provenance} notification {}",
                sanitize_terminal(&data.text)
            ),
        },
        ActivityData::Error(data) => {
            writeln!(
                out,
                "  [{seq}]{provenance} error {}",
                sanitize_terminal(&data.text)
            )
        }
        ActivityData::Output(data) => {
            writeln!(
                out,
                "  [{seq}]{provenance} output {}",
                sanitize_terminal(&data.text)
            )
        }
        ActivityData::Unknown(data) => writeln!(
            out,
            "  [{seq}]{provenance} unknown {} count={}",
            sanitize_terminal(item.source_type.as_deref().unwrap_or("unknown")),
            data.count
        ),
        ActivityData::Omitted(data) => {
            writeln!(
                out,
                "  [{seq}]{provenance} omittedBytes={}",
                data.omitted_bytes
            )
        }
    }
}
