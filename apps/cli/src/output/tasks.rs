//! Human and `--json` rendering for the `tasks` command family.

use std::io::{self, Write};

use protocol::{
    ActivityItem, ActivityPage, RelatedTaskSummary, RoundDetail, RoundPage, RoundStats,
    RoundSummary, TaskBundleImportRequest, TaskBundleImportResponse, TaskEligibility,
    TaskListResponse, TaskReadResponse, TaskRecord, TaskTreeResponse, TriggerTaskResponse,
};

use super::{label, list, optional, sanitize_terminal, truncate};

/// Print the receipt of one manual draft trigger.
pub fn task_trigger<W: Write>(out: &mut W, response: &TriggerTaskResponse) -> io::Result<()> {
    writeln!(out, "Task: {}", response.task_id)?;
    writeln!(out, "Status: {}", response.status.as_str())
}

/// Print one Task read within the credential's visibility.
pub fn task_read<W: Write>(out: &mut W, read: &TaskReadResponse) -> io::Result<()> {
    match read {
        TaskReadResponse::Full {
            task,
            related,
            related_truncated,
        } => {
            task_record(out, task)?;
            if !related.is_empty() {
                writeln!(out, "RelatedTasks:")?;
                for related in related {
                    writeln!(
                        out,
                        "  {}  {}  {}",
                        related.id,
                        related.state.as_str(),
                        truncate(&sanitize_terminal(&related.title), 40)
                    )?;
                }
                if *related_truncated {
                    writeln!(out, "  (more related Tasks exist than shown)")?;
                }
            }
        }
        TaskReadResponse::Related { summary } => related_summary(out, summary)?,
    }
    Ok(())
}

/// Print one Round page, ascending by number.
pub fn round_list<W: Write>(out: &mut W, page: &RoundPage) -> io::Result<()> {
    writeln!(
        out,
        "NUMBER | STATE | STARTED-AT-MS | ENDED-AT-MS | STEPS | TOOL | REQUEST"
    )?;
    for round in &page.rounds {
        let state = round
            .reason
            .map_or_else(|| "open".to_string(), |reason| label(&reason));
        let tool = match (
            tool_duration(round),
            tool_latency_share(round),
            tool_error_rate(round),
        ) {
            (Some(duration), share, rate) => {
                let share = percent_or_dash(share);
                let calls = table_count(round.tool_call_count);
                let errors = table_count(round.tool_error_count);
                format!(
                    "{duration}ms share={share} errors={errors}/{calls} rate={}",
                    percent_or_dash(rate)
                )
            }
            _ => "-".to_string(),
        };
        writeln!(
            out,
            "{:<6} {:<9} {:>14} {:>14} {:>5}  {:<40}  {}",
            round.number,
            state,
            round.started_at_ms,
            optional(round.ended_at_ms.as_ref()),
            format!("{}/{}", round.completed_steps, round.known_steps),
            tool,
            round
                .request_id
                .as_deref()
                .map_or_else(|| "-".to_string(), sanitize_terminal),
        )?;
    }
    match page.next_after {
        Some(next) => writeln!(out, "nextAfter: {next}"),
        None => writeln!(out, "nextAfter: none"),
    }
}

/// Print one Round with its latest Progress and optional Result.
pub fn round_detail<W: Write>(out: &mut W, detail: &RoundDetail) -> io::Result<()> {
    round_fields(out, &detail.summary)?;
    write_round_progress(out, detail.progress.as_deref())?;
    match &detail.result {
        Some(result) => {
            writeln!(out, "Result:")?;
            for line in result.lines() {
                writeln!(out, "  {}", sanitize_terminal(line))?;
            }
        }
        None => writeln!(out, "Result: none")?,
    }
    Ok(())
}

fn round_fields<W: Write>(out: &mut W, round: &RoundSummary) -> io::Result<()> {
    writeln!(out, "Task: {}", round.task_id)?;
    writeln!(out, "Round: {}", round.number)?;
    writeln!(
        out,
        "State: {}",
        round
            .reason
            .map_or_else(|| "open".to_string(), |reason| label(&reason))
    )?;
    writeln!(out, "StartedAtMs: {}", round.started_at_ms)?;
    writeln!(out, "EndedAtMs: {}", optional(round.ended_at_ms.as_ref()))?;
    writeln!(
        out,
        "RequestId: {}",
        round
            .request_id
            .as_deref()
            .map_or_else(|| "none".to_string(), sanitize_terminal)
    )?;
    writeln!(
        out,
        "Steps: {}/{}",
        round.completed_steps, round.known_steps
    )?;
    write_usage(out, round.usage.as_ref())?;
    write_round_tool_metrics(out, round)
}

fn write_round_tool_metrics<W: Write>(out: &mut W, round: &RoundSummary) -> io::Result<()> {
    let duration = tool_duration(round)
        .map_or_else(|| "unknown".to_string(), |duration| format!("{duration}ms"));
    writeln!(
        out,
        "Tool: duration={} latencyShare={} calls={} errors={} errorRate={}",
        duration,
        percent_or_unknown(tool_latency_share(round)),
        optional_count(round.tool_call_count),
        optional_count(round.tool_error_count),
        percent_or_unknown(tool_error_rate(round)),
    )
}

fn tool_duration(round: &RoundSummary) -> Option<u64> {
    round
        .tool_duration_ms
        .filter(|_| round.tool_call_count.is_some())
}

fn tool_latency_share(round: &RoundSummary) -> Option<f64> {
    let duration = tool_duration(round)?;
    let ended = round.ended_at_ms?;
    let round_duration = u64::try_from(ended.saturating_sub(round.started_at_ms)).ok()?;
    (round_duration > 0).then(|| (duration as f64 / round_duration as f64).clamp(0.0, 1.0))
}

fn tool_error_rate(round: &RoundSummary) -> Option<f64> {
    let errors = round.tool_error_count?;
    let calls = round.tool_call_count?;
    (calls > 0).then_some(errors as f64 / calls as f64)
}

fn percent_or_dash(value: Option<f64>) -> String {
    value.map_or_else(|| "-".to_string(), |ratio| format!("{:.1}%", ratio * 100.0))
}

fn percent_or_unknown(value: Option<f64>) -> String {
    value.map_or_else(
        || "unknown".to_string(),
        |ratio| format!("{:.1}%", ratio * 100.0),
    )
}

fn optional_count(value: Option<u64>) -> String {
    value.map_or_else(|| "unknown".to_string(), |count| count.to_string())
}

fn table_count(value: Option<u64>) -> String {
    value.map_or_else(|| "-".to_string(), |count| count.to_string())
}

/// Print the latest Round-local Progress snapshot in step-index order.
///
/// `none` means no report was accepted for this Round; `(empty plan)` is an explicit `[]`.
fn write_round_progress<W: Write>(
    out: &mut W,
    steps: Option<&[protocol::ProgressStep]>,
) -> io::Result<()> {
    let Some(steps) = steps else {
        writeln!(out, "Progress: none")?;
        return Ok(());
    };
    if steps.is_empty() {
        writeln!(out, "Progress: (empty plan)")?;
        return Ok(());
    }
    writeln!(out, "Progress:")?;
    for step in steps {
        let detail = step
            .detail
            .as_deref()
            .filter(|detail| !detail.is_empty())
            .map_or_else(String::new, |detail| {
                format!("  detail: {}", sanitize_terminal(detail))
            });
        writeln!(
            out,
            "  {} {} [{}]{detail}",
            step.index,
            sanitize_terminal(&step.title),
            label(&step.status)
        )?;
        writeln!(out, "    EstimateMin: {}", step.estimate_min)?;
        if step.started_at_ms.is_some() || step.ended_at_ms.is_some() {
            writeln!(
                out,
                "    StartedAtMs: {}  EndedAtMs: {}",
                optional(step.started_at_ms.as_ref()),
                optional(step.ended_at_ms.as_ref())
            )?;
        }
    }
    Ok(())
}

fn write_usage<W: Write>(out: &mut W, usage: Option<&protocol::Usage>) -> io::Result<()> {
    let Some(usage) = usage else {
        return writeln!(out, "Usage: unknown");
    };
    writeln!(
        out,
        "Usage: input={} output={} cacheRead={} cacheWrite={} reasoning={}",
        optional(usage.input_tokens.as_ref()),
        optional(usage.output_tokens.as_ref()),
        optional(usage.cache_read_tokens.as_ref()),
        optional(usage.cache_write_tokens.as_ref()),
        optional(usage.reasoning_tokens.as_ref()),
    )
}

/// Print derived Task-wide Round aggregates; unknown usage is not zero.
fn write_rounds<W: Write>(out: &mut W, rounds: &RoundStats) -> io::Result<()> {
    writeln!(out, "Rounds:")?;
    writeln!(out, "  Current: {}", optional(rounds.current.as_ref()))?;
    writeln!(out, "  Observed: {}", rounds.observed)?;
    writeln!(out, "  Settled: {}", rounds.settled)?;
    writeln!(
        out,
        "  Steps: {}/{}",
        rounds.completed_steps, rounds.known_steps
    )?;
    writeln!(out, "  ActiveMs: {}", rounds.active_ms)?;
    write_usage(out, rounds.usage.as_ref())
}

fn related_summary<W: Write>(out: &mut W, summary: &RelatedTaskSummary) -> io::Result<()> {
    writeln!(out, "Task: {}", summary.id)?;
    writeln!(out, "Title: {}", sanitize_terminal(&summary.title))?;
    writeln!(out, "Status: {}", summary.state.as_str())?;
    writeln!(out, "Parent: {}", optional(summary.parent_task_id.as_ref()))?;
    writeln!(out, "Depth: {}", summary.depth)?;
    writeln!(out, "Dependencies: {}", list(&summary.dependencies))?;
    writeln!(out, "Summary: limited one-hop related-Task view")
}

pub fn task_receipt<W: Write>(out: &mut W, receipt: &protocol::TaskReceipt) -> io::Result<()> {
    writeln!(out, "Task: {}", receipt.id)?;
    if let Some(status) = receipt.status {
        writeln!(out, "Status: {}", status.as_str())?;
    } else {
        writeln!(out, "Kind: coordination")?;
    }
    writeln!(out, "Owner: {}", optional(receipt.owner_worker_id.as_ref()))
}

/// Print one authoritative Task record, including its claim, Rounds, and activity count.
pub fn task_record<W: Write>(out: &mut W, record: &TaskRecord) -> io::Result<()> {
    writeln!(out, "Task: {}", record.id)?;
    writeln!(out, "Title: {}", sanitize_terminal(&record.task.title))?;
    writeln!(out, "Space: {}", record.task.space_id)?;
    writeln!(out, "Status: {}", record.state.as_str())?;
    writeln!(out, "Priority: {}", record.task.priority.as_str())?;
    writeln!(out, "Owner: {}", optional(record.owner_worker_id.as_ref()))?;
    writeln!(out, "Root: {}", record.root_task_id)?;
    writeln!(
        out,
        "Parent: {}",
        optional(record.task.parent_task_id.as_ref())
    )?;
    writeln!(out, "Depth: {}", record.depth)?;
    writeln!(out, "Dependencies: {}", list(&record.task.dependencies))?;
    if record.blocked_by.is_empty() {
        writeln!(out, "BlockedBy: none")?;
    } else {
        writeln!(out, "BlockedBy:")?;
        for blocker in &record.blocked_by {
            writeln!(
                out,
                "  {} ({}, {})",
                blocker.task_id,
                blocker.status.as_str(),
                blocker.condition.as_str()
            )?;
        }
    }
    write_claim(out, record)?;
    write_rounds(out, &record.rounds)?;
    if let Some(diagnostic) = &record.failure_diagnostic {
        writeln!(out, "FailureDiagnostic:")?;
        for line in diagnostic.lines() {
            writeln!(out, "  {}", sanitize_terminal(line))?;
        }
    }
    if let Some(result) = &record.deliverable.result {
        writeln!(out, "Result:")?;
        writeln!(out, "  RecordedAtMs: {}", result.recorded_at_ms)?;
        writeln!(out, "  Sha256: {}", result.sha256)?;
        for line in result.markdown.lines() {
            writeln!(out, "  {}", sanitize_terminal(line))?;
        }
    }
    if !record.deliverable.artifacts.is_empty() {
        writeln!(out, "Artifacts:")?;
        for artifact in &record.deliverable.artifacts {
            writeln!(
                out,
                "  {}  {}  {} bytes  {}{}",
                artifact.id,
                sanitize_terminal(&artifact.name),
                artifact.size_bytes,
                artifact
                    .media_type
                    .as_deref()
                    .unwrap_or("unknown media type"),
                artifact
                    .source_round_number
                    .map(|number| format!("  Round {number}"))
                    .unwrap_or_default()
            )?;
        }
    }
    if !record.deliverable.links.is_empty() {
        writeln!(out, "Links:")?;
        for link in &record.deliverable.links {
            writeln!(
                out,
                "  {}  {}  {}{}",
                link.id,
                link.title
                    .as_deref()
                    .map_or_else(|| "untitled".to_string(), sanitize_terminal),
                sanitize_terminal(&link.url),
                link.source_round_number
                    .map(|number| format!("  Round {number}"))
                    .unwrap_or_default()
            )?;
        }
    }
    writeln!(out, "ActivityCount: {}", record.activity_count)?;
    if let Some(run) = &record.run {
        writeln!(out, "Run:")?;
        writeln!(out, "  ExecutorKind: {}", run.executor_kind.as_str())?;
        writeln!(out, "  Model: {}", optional(run.model.as_ref()))?;
        writeln!(out, "  SessionId: {}", optional(run.session_id.as_ref()))?;
        writeln!(
            out,
            "  StartedAtMs: {}",
            optional(run.started_at_ms.as_ref())
        )?;
        writeln!(out, "  EndedAtMs: {}", optional(run.ended_at_ms.as_ref()))?;
        // The final native turn's outcome; absent is unknown, never a success verdict.
        if let Some(outcome) = run.end_outcome {
            writeln!(out, "  EndOutcome: {}", label(&outcome))?;
        }
    }
    Ok(())
}

fn write_claim<W: Write>(out: &mut W, record: &TaskRecord) -> io::Result<()> {
    writeln!(out, "WorkerOnline: {}", record.worker_online)?;
    writeln!(out, "ControlAvailable: {}", record.control_available)?;
    match &record.claimed_worker_id {
        None => writeln!(out, "Claim: none"),
        Some(worker_id) => {
            writeln!(out, "Claim:")?;
            writeln!(out, "  Worker: {worker_id}")?;
            writeln!(out, "  Slot: {}", optional(record.slot_id.as_ref()))?;
            let executor = record
                .executor_kind
                .map_or_else(|| "none".to_string(), |kind| kind.as_str().to_string());
            writeln!(out, "  ExecutorKind: {executor}")?;
            writeln!(
                out,
                "  ClaimedAtMs: {}",
                optional(record.claimed_at_ms.as_ref())
            )?;
            writeln!(
                out,
                "  ClaimReleasedAtMs: {}",
                optional(record.claim_released_at_ms.as_ref())
            )?;
            let cancel_state = record
                .cancel_state
                .as_ref()
                .map_or_else(|| "none".to_string(), label);
            writeln!(out, "  CancelState: {cancel_state}")?;
            Ok(())
        }
    }
}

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
            task.state.as_str(),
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
            task.state.as_str(),
            sanitize_terminal(&task.task.title)
        )?;
    }
    for related in &tree.related {
        writeln!(
            out,
            "  related {}  {}  {}",
            related.id,
            related.state.as_str(),
            truncate(&sanitize_terminal(&related.title), 40)
        )?;
    }
    if tree.related_truncated {
        writeln!(out, "related truncated: true")?;
    }
    writeln!(out, "truncated: {}", tree.truncated)
}

/// Print one Task's claimability diagnostics (`eligibility`).
pub fn task_eligibility<W: Write>(out: &mut W, eligibility: &TaskEligibility) -> io::Result<()> {
    writeln!(out, "Task: {}", eligibility.task_id)?;
    writeln!(out, "Claimable: {}", eligibility.claimable)?;
    if eligibility.blocked_by.is_empty() {
        writeln!(out, "BlockedBy: none")?;
    } else {
        writeln!(out, "BlockedBy:")?;
        for blocker in &eligibility.blocked_by {
            writeln!(out, "  {} ({})", blocker.task_id, blocker.status.as_str())?;
        }
    }
    Ok(())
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
            .map_or("unknown", |task| {
                task.status.map_or("coordination", |status| status.as_str())
            });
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
