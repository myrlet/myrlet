//! Task list, tree, and bundle rendering for the `tasks` command family.

use std::io::{self, Write};

use protocol::{
    TaskBundleImportRequest, TaskBundleImportResponse, TaskListResponse, TaskTreeResponse,
};

use super::super::{list, sanitize_terminal, truncate};

/// Print the bounded Task summary page.
pub fn task_list<W: Write>(out: &mut W, page: &TaskListResponse) -> io::Result<()> {
    writeln!(
        out,
        "ID | STATUS | PRIORITY | CLAIM | ROUNDS | ACTIVITY | SPACE | TITLE"
    )?;
    for task in &page.tasks {
        let claim = task
            .claimed_worker_id
            .as_ref()
            .map_or_else(|| "-".to_string(), |worker_id| worker_id.to_string());
        let blocked = if task.blocked_by.is_empty() {
            String::new()
        } else {
            format!(" blocked:{}", task.blocked_by.len())
        };
        let rounds = task.rounds.current.map_or_else(
            || format!("{}", task.rounds.observed),
            |current| format!("{current}/{}", task.rounds.observed),
        );
        writeln!(
            out,
            "{:<36} {:<10} {:<9} {:<20} {:>7} {:>8} {:<16}  {:<24}{}",
            task.id,
            task.status.as_str(),
            task.priority.as_str(),
            claim,
            rounds,
            task.activity_count,
            task.space_id,
            truncate(&sanitize_terminal(&task.title), 24),
            blocked
        )?;
    }
    writeln!(
        out,
        "total {} task(s), truncated: {}",
        page.total_tasks, page.truncated
    )?;
    match &page.next_cursor {
        Some(cursor) => writeln!(out, "NextCursor: {}", sanitize_terminal(cursor)),
        None => writeln!(out, "NextCursor: none"),
    }
}

/// Print a bounded Task tree.
pub fn task_tree<W: Write>(out: &mut W, tree: &TaskTreeResponse) -> io::Result<()> {
    writeln!(out, "Root: {}", tree.root_task_id)?;
    for task in &tree.tasks {
        let indent = "  ".repeat(task.depth.saturating_sub(1) as usize);
        writeln!(
            out,
            "{indent}{}  {}  {}",
            task.id,
            task.status.as_str(),
            sanitize_terminal(&task.task.title)
        )?;
    }
    for related in &tree.related {
        writeln!(
            out,
            "  related {}  {}  {}",
            related.id,
            related.status.as_str(),
            truncate(&sanitize_terminal(&related.title), 40)
        )?;
    }
    if tree.related_truncated {
        writeln!(out, "related truncated: true")?;
    }
    writeln!(out, "truncated: {}", tree.truncated)
}

/// Print a Bundle import response.
pub fn bundle_import<W: Write>(out: &mut W, response: &TaskBundleImportResponse) -> io::Result<()> {
    writeln!(out, "Imported {} task(s)", response.tasks.len())?;
    writeln!(out, "Eligible now: {}", list(&response.eligible_task_ids))?;
    for (client_ref, id) in &response.client_ref_to_task_id {
        let status = response
            .tasks
            .iter()
            .find(|task| &task.id == id)
            .map_or("unknown", |task| task.status.as_str());
        writeln!(
            out,
            "  {} -> {id} ({status})",
            sanitize_terminal(client_ref)
        )?;
    }
    Ok(())
}

/// Print an offline Bundle validation and topological plan.
pub fn bundle_dry_run<W: Write>(out: &mut W, request: &TaskBundleImportRequest) -> io::Result<()> {
    writeln!(out, "Dry run: valid")?;
    writeln!(out, "Tasks: {}", request.tasks.len())?;
    for (index, task) in request.tasks.iter().enumerate() {
        let mut labels = Vec::new();
        if let Some(client_ref) = &task.client_ref {
            labels.push(format!("clientRef={}", sanitize_terminal(client_ref)));
        }
        if let Some(handle) = &task.handle {
            labels.push(format!("handle={}", sanitize_terminal(handle.as_str())));
        }
        if let Some(role) = &task.role {
            labels.push(format!("role={}", sanitize_terminal(role.as_str())));
        }
        if labels.is_empty() {
            writeln!(out, "  {}. {}", index + 1, sanitize_terminal(&task.title))?;
        } else {
            writeln!(
                out,
                "  {}. {} [{}]",
                index + 1,
                sanitize_terminal(&task.title),
                labels.join(", ")
            )?;
        }
        if task.dependencies.is_empty() {
            writeln!(out, "     deps: none")?;
        } else {
            let dependencies = task
                .dependencies
                .iter()
                .map(|dependency| {
                    format!(
                        "{} ({})",
                        sanitize_terminal(dependency.task_id.as_str()),
                        dependency.condition.as_str()
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(out, "     deps: {dependencies}")?;
        }
    }
    Ok(())
}
