//! Round, usage, and tool-metric rendering for the `tasks` command family.

use std::io::{self, Write};

use protocol::{RoundDetail, RoundPage, RoundStats, RoundSummary};

use super::super::{label, optional, sanitize_terminal};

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
        optional_count(usage.input_tokens),
        optional_count(usage.output_tokens),
        optional_count(usage.cache_read_tokens),
        optional_count(usage.cache_write_tokens),
        optional_count(usage.reasoning_tokens),
    )
}

/// Print derived Task-wide Round aggregates; unknown usage is not zero.
pub(crate) fn write_rounds<W: Write>(out: &mut W, rounds: &RoundStats) -> io::Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_usage_counters_render_as_unknown() {
        let mut out = Vec::new();
        write_usage(&mut out, Some(&protocol::Usage::default())).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            text.trim_end(),
            "Usage: input=unknown output=unknown cacheRead=unknown cacheWrite=unknown reasoning=unknown"
        );
    }
}
