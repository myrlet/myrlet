//! Independent Result, Usage and tool observations, including idempotent retries.

use protocol::{TaskId, Usage};
use rusqlite::{params, Connection, OptionalExtension};

use super::reads::numbered_round_sql;
use super::round_row;
use crate::error::StoreError;

fn unsigned_to_sql(value: u64) -> i64 {
    value as i64
}

fn usage_sql_values(usage: Option<&Usage>) -> [Option<i64>; 5] {
    let Some(usage) = usage else {
        return [None; 5];
    };
    [
        usage.input_tokens.map(unsigned_to_sql),
        usage.output_tokens.map(unsigned_to_sql),
        usage.cache_read_tokens.map(unsigned_to_sql),
        usage.cache_write_tokens.map(unsigned_to_sql),
        usage.reasoning_tokens.map(unsigned_to_sql),
    ]
}

/// Store a Round-owned Result and/or Usage observation.
///
/// An older stamp is rejected when it would change stored data, and acknowledged as a
/// duplicate when it matches. Absent fields do not clear a stored value. Returns whether
/// the row changed.
pub fn record_round_result(
    conn: &Connection,
    task_id: &TaskId,
    number: u32,
    report: &protocol::RoundResultReport,
) -> Result<bool, StoreError> {
    if report
        .text
        .as_ref()
        .is_some_and(|text| text.len() > protocol::MAX_OUTPUT_TEXT_BYTES)
    {
        return Err(StoreError::invalid("round result exceeds the output bound"));
    }
    let tool_metrics = report.tool_metrics().map_err(StoreError::invalid)?;
    let (row, result_stamp, usage_stamp, tool_stamp) = conn
        .query_row(
            &numbered_round_sql(
                ", result_observed_at_ms, usage_observed_at_ms, tool_observed_at_ms",
            ),
            params![task_id.as_str(), i64::from(number)],
            |row| {
                Ok((
                    round_row(row)?,
                    row.get("result_observed_at_ms")?,
                    row.get("usage_observed_at_ms")?,
                    row.get("tool_observed_at_ms")?,
                ))
            },
        )
        .optional()?
        .ok_or(StoreError::NotFound)?;
    if let Some((duration, _, _)) = tool_metrics {
        let Some(ended_at_ms) = row.ended_at_ms else {
            return Err(StoreError::InvalidTransition);
        };
        let round_duration =
            u64::try_from(ended_at_ms.saturating_sub(row.started_at_ms)).unwrap_or(0);
        if duration > round_duration {
            return Err(StoreError::invalid(
                "tool duration exceeds the Round duration",
            ));
        }
    }
    let result_text = report
        .text
        .as_deref()
        .filter(|text| !text.trim().is_empty());
    let apply_text = field_applies(
        report.observed_at_ms,
        report.text.is_some(),
        result_stamp,
        result_text == row.result_text.as_deref(),
    )?;
    let apply_usage = field_applies(
        report.observed_at_ms,
        report.usage.is_some(),
        usage_stamp,
        report.usage.as_ref() == row.usage.as_ref(),
    )?;
    let stored_tools = (
        row.tool_duration_ms,
        row.tool_call_count,
        row.tool_error_count,
    );
    let reported_tools = (
        report.tool_duration_ms,
        report.tool_call_count,
        report.tool_error_count,
    );
    let apply_tools = field_applies(
        report.observed_at_ms,
        tool_metrics.is_some(),
        tool_stamp,
        reported_tools == stored_tools,
    )?;
    if !apply_text && !apply_usage && !apply_tools {
        return Ok(false);
    }
    let [input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens] =
        usage_sql_values(if apply_usage {
            report.usage.as_ref()
        } else {
            None
        });
    let tool_duration = report.tool_duration_ms.map(unsigned_to_sql);
    let tool_calls = report.tool_call_count.map(unsigned_to_sql);
    let tool_errors = report.tool_error_count.map(unsigned_to_sql);
    conn.execute(
        "UPDATE task_rounds SET \
         result_text = CASE WHEN ?1 THEN ?2 ELSE result_text END, \
         result_observed_at_ms = CASE WHEN ?1 THEN ?3 ELSE result_observed_at_ms END, \
         has_result = CASE WHEN ?1 THEN ?2 IS NOT NULL ELSE has_result END, \
         has_usage = CASE WHEN ?4 THEN 1 ELSE has_usage END, \
         usage_input_tokens = CASE WHEN ?4 THEN ?5 ELSE usage_input_tokens END, \
         usage_output_tokens = CASE WHEN ?4 THEN ?6 ELSE usage_output_tokens END, \
         usage_cache_read_tokens = CASE WHEN ?4 THEN ?7 ELSE usage_cache_read_tokens END, \
         usage_cache_write_tokens = CASE WHEN ?4 THEN ?8 ELSE usage_cache_write_tokens END, \
         usage_reasoning_tokens = CASE WHEN ?4 THEN ?9 ELSE usage_reasoning_tokens END, \
         usage_observed_at_ms = CASE WHEN ?4 THEN ?3 ELSE usage_observed_at_ms END, \
         tool_duration_ms = CASE WHEN ?10 THEN ?11 ELSE tool_duration_ms END, \
         tool_call_count = CASE WHEN ?10 THEN ?12 ELSE tool_call_count END, \
         tool_error_count = CASE WHEN ?10 THEN ?13 ELSE tool_error_count END, \
         tool_observed_at_ms = CASE WHEN ?10 THEN ?3 ELSE tool_observed_at_ms END \
         WHERE task_id = ?14 AND number = ?15",
        params![
            apply_text,
            result_text,
            report.observed_at_ms,
            apply_usage,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            reasoning_tokens,
            apply_tools,
            tool_duration,
            tool_calls,
            tool_errors,
            task_id.as_str(),
            i64::from(number)
        ],
    )?;
    Ok(true)
}

/// Whether a present field should be stored. An absent field is skipped. An older stamp that
/// would change the stored value is stale; an identical older or equal observation is a no-op.
fn field_applies(
    observed_at_ms: i64,
    present: bool,
    stored_stamp: Option<i64>,
    same_value: bool,
) -> Result<bool, StoreError> {
    if !present {
        return Ok(false);
    }
    match stored_stamp {
        Some(stamp) if observed_at_ms < stamp => {
            if same_value {
                Ok(false)
            } else {
                Err(StoreError::StaleWrite)
            }
        }
        Some(stamp) if observed_at_ms == stamp && same_value => Ok(false),
        _ => Ok(true),
    }
}

/// The canonical text of a complete final output Activity, if it is one.
///
/// A completed assistant message or the non-Harness actual-output kind qualifies; any other
/// item is not a Round Result and is never fabricated into one.
pub fn result_text(item: &protocol::ActivityItem) -> Option<&str> {
    match &item.data {
        protocol::ActivityData::Message(message)
            if message.role == protocol::MessageRole::Assistant
                && message.status == protocol::ActivityStatus::Completed =>
        {
            Some(&message.text)
        }
        protocol::ActivityData::Output(output) => Some(&output.text),
        _ => None,
    }
}

/// Store a Round Result for a Task this Worker claimed.
pub fn record_round_result_for_worker(
    conn: &mut Connection,
    worker_id: &protocol::WorkerId,
    task_id: &TaskId,
    number: u32,
    report: &protocol::RoundResultReport,
    now_ms: i64,
) -> Result<
    (
        protocol::RoundResultReceipt,
        Vec<protocol::HubEventEnvelope>,
    ),
    StoreError,
> {
    let tx = conn.transaction()?;
    crate::access::require_claimant(&tx, worker_id, task_id)?;
    let changed = record_round_result(&tx, task_id, number, report)?;
    let events = if changed {
        vec![crate::events::invalidation(
            crate::tasks::EVENT_TASK_LIFECYCLE,
            serde_json::json!({ "taskId": task_id.as_str(), "roundNumber": number }),
            now_ms,
        )]
    } else {
        Vec::new()
    };
    tx.commit()?;
    Ok((
        protocol::RoundResultReceipt {
            task_id: task_id.clone(),
            round_number: number,
            duplicate: !changed,
        },
        events,
    ))
}
