use protocol::{ProgressSummary, RoundStats};
use rusqlite::{params, Connection};

use super::*;

fn task_connection() -> (Connection, TaskId) {
    let conn = Connection::open_in_memory().unwrap();
    crate::schema::initialize(&conn, false).unwrap();
    let id = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    conn.execute(
        "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
                            status, created_at_ms, updated_at_ms) \
         VALUES (?1, ?1, 0, 'general', 't', '{}', 'running', 0, 0)",
        params![id.as_str()],
    )
    .unwrap();
    (conn, id)
}

fn summary(total_steps: u32, resolved_steps: u32) -> ProgressSummary {
    ProgressSummary {
        resolved_steps,
        total_steps,
        percentage: None,
    }
}

fn report(
    observed_at_ms: i64,
    text: Option<&str>,
    usage: Option<Usage>,
) -> protocol::RoundResultReport {
    protocol::RoundResultReport {
        observed_at_ms,
        text: text.map(str::to_owned),
        usage,
        tool_duration_ms: None,
        tool_call_count: None,
        tool_error_count: None,
    }
}

#[test]
fn progress_write_derives_summary_fields_and_round_trips_detail() {
    let (conn, id) = task_connection();
    insert_open_round(&conn, &id, 1, None, 100).unwrap();
    let progress = r#"{"progress":[
        {"index":1,"title":"a","status":"done","estimateMin":1},
        {"index":2,"title":"b","status":"running","estimateMin":2},
        {"index":3,"title":"c","status":"skipped","estimateMin":1}
    ]}"#;
    write_progress(&conn, &id, 1, progress, summary(3, 2), 110, 120).unwrap();

    let detail = read_round_detail(&conn, &id, 1).unwrap();
    assert_eq!(detail.summary.completed_steps, 2);
    assert_eq!(detail.summary.known_steps, 3);
    assert!(!detail.summary.has_result);
    assert!(detail.summary.usage.is_none());
    assert_eq!(detail.progress.as_ref().unwrap().len(), 3);
    let page = read_rounds(&conn, &id, None, 20).unwrap();
    assert_eq!(page.rounds, vec![detail.summary.clone()]);

    write_progress(&conn, &id, 1, r#"{"progress":[]}"#, summary(0, 0), 130, 140).unwrap();
    let detail = read_round_detail(&conn, &id, 1).unwrap();
    assert_eq!(detail.summary.completed_steps, 0);
    assert_eq!(detail.summary.known_steps, 0);
    assert_eq!(detail.progress.as_deref(), Some(&[][..]));
}

#[test]
fn result_write_derives_has_result_and_typed_usage_columns() {
    let (conn, id) = task_connection();
    insert_open_round(&conn, &id, 1, None, 100).unwrap();
    let usage = Usage {
        input_tokens: Some(u64::MAX),
        output_tokens: Some(i64::MAX as u64 + 1),
        cache_read_tokens: Some(0),
        cache_write_tokens: None,
        reasoning_tokens: Some(7),
    };
    record_round_result(&conn, &id, 1, &report(20, Some("final"), Some(usage))).unwrap();
    let row = load_round(&conn, &id, 1).unwrap();
    assert!(row.has_result);
    assert_eq!(row.result_text.as_deref(), Some("final"));
    assert_eq!(row.usage, Some(usage));

    // A whitespace-only result normalizes to NULL.
    record_round_result(&conn, &id, 1, &report(30, Some("   "), None)).unwrap();
    let detail = read_round_detail(&conn, &id, 1).unwrap();
    assert!(!detail.summary.has_result);
    assert!(detail.result.is_none());
    let row = load_round(&conn, &id, 1).unwrap();
    assert!(row.result_text.is_none() && !row.has_result);
    assert_eq!(
        detail.summary.usage,
        Some(usage),
        "absent Usage never clears"
    );

    // An all-null Usage report is still a reported Usage, not absence.
    record_round_result(&conn, &id, 1, &report(40, None, Some(Usage::default()))).unwrap();
    let detail = read_round_detail(&conn, &id, 1).unwrap();
    assert_eq!(detail.summary.usage, Some(Usage::default()));
    assert!(!detail.summary.has_result);
}

#[test]
fn round_list_projection_skips_detail_columns() {
    let (conn, id) = task_connection();
    insert_open_round(&conn, &id, 1, None, 100).unwrap();
    record_round_result(&conn, &id, 1, &report(150, Some("final"), None)).unwrap();
    conn.execute(
        "UPDATE task_rounds SET result_text = CAST(x'FF' AS TEXT), \
         progress_json = 'not-json' WHERE task_id = ?1",
        params![id.as_str()],
    )
    .unwrap();
    assert_eq!(read_rounds(&conn, &id, None, 20).unwrap().rounds.len(), 1);
    assert!(read_round_detail(&conn, &id, 1).is_err());
}

#[test]
fn derived_statistics_aggregate_across_rounds_with_unsigned_usage() {
    let (conn, id) = task_connection();
    insert_open_round(&conn, &id, 1, None, 100).unwrap();
    write_progress(&conn, &id, 1, r#"{"progress":[]}"#, summary(3, 2), 110, 120).unwrap();
    let usage = Usage {
        input_tokens: Some(u64::MAX),
        output_tokens: Some(i64::MAX as u64 + 1),
        cache_read_tokens: Some(0),
        cache_write_tokens: None,
        reasoning_tokens: Some(7),
    };
    record_round_result(&conn, &id, 1, &report(150, Some("settled"), Some(usage))).unwrap();
    close_round(&conn, &id, 1, RoundEndReason::Idle, 300, 305).unwrap();

    insert_open_round(&conn, &id, 2, None, 500).unwrap();
    write_progress(&conn, &id, 2, r#"{"progress":[]}"#, summary(1, 0), 510, 520).unwrap();
    record_round_result(&conn, &id, 2, &report(550, None, Some(usage))).unwrap();

    let stats = load_round_stats(&conn, std::slice::from_ref(&id)).unwrap();
    let from_rows = stats.get(&id).unwrap();
    assert_eq!(from_rows.observed, 2);
    assert_eq!(from_rows.settled, 1);
    assert_eq!(from_rows.current, Some(2));
    assert_eq!(from_rows.known_steps, 4);
    assert_eq!(from_rows.completed_steps, 2);
    assert_eq!(from_rows.active_ms, 200);
    assert_eq!(from_rows.settled_received_at_ms, Some(305));
    let total = from_rows.usage.unwrap();
    assert_eq!(total.input_tokens, Some(u64::MAX), "accumulation saturates");
    assert_eq!(
        total.output_tokens,
        Some(u64::MAX),
        "accumulation saturates"
    );
    assert_eq!(total.cache_read_tokens, Some(0));
    assert_eq!(total.cache_write_tokens, None);
    assert_eq!(total.reasoning_tokens, Some(14));
}

#[test]
fn aggregate_projection_matches_the_round_summaries() {
    let (conn, id) = task_connection();
    let usage = Usage {
        input_tokens: Some(40),
        output_tokens: Some(7),
        ..Usage::default()
    };
    insert_open_round(&conn, &id, 1, Some("round_1"), 100).unwrap();
    write_progress(&conn, &id, 1, r#"{"progress":[]}"#, summary(4, 3), 110, 120).unwrap();
    record_round_result(&conn, &id, 1, &report(150, Some("first"), Some(usage))).unwrap();
    close_round(&conn, &id, 1, RoundEndReason::Idle, 260, 270).unwrap();

    insert_open_round(&conn, &id, 2, None, 300).unwrap();
    close_round(&conn, &id, 2, RoundEndReason::Closed, 700, 710).unwrap();

    insert_open_round(&conn, &id, 3, None, 800).unwrap();
    write_progress(&conn, &id, 3, r#"{"progress":[]}"#, summary(2, 1), 810, 820).unwrap();

    let rounds = read_rounds(&conn, &id, None, 20).unwrap().rounds;
    let mut expected = RoundStats::default();
    for round in &rounds {
        expected.observed = expected.observed.saturating_add(1);
        expected.completed_steps = expected
            .completed_steps
            .saturating_add(round.completed_steps);
        expected.known_steps = expected.known_steps.saturating_add(round.known_steps);
        if let Some(ended) = round.ended_at_ms {
            expected.settled = expected.settled.saturating_add(1);
            expected.settled_received_at_ms = expected
                .settled_received_at_ms
                .max(round.settled_received_at_ms);
            expected.active_ms = expected.active_ms.saturating_add(
                u64::try_from(ended.saturating_sub(round.started_at_ms)).unwrap_or(0),
            );
        } else {
            expected.current = Some(round.number);
        }
        if let Some(usage) = round.usage.as_ref() {
            expected
                .usage
                .get_or_insert_with(Usage::default)
                .accumulate(usage);
        }
    }
    let stats = load_round_stats(&conn, std::slice::from_ref(&id)).unwrap();
    assert_eq!(stats.get(&id), Some(&expected));
}

#[test]
fn aggregate_projection_reads_only_typed_summary_columns() {
    let (conn, id) = task_connection();
    insert_open_round(&conn, &id, 1, None, 100).unwrap();
    write_progress(&conn, &id, 1, r#"{"progress":[]}"#, summary(2, 1), 110, 120).unwrap();
    record_round_result(&conn, &id, 1, &report(150, Some("final"), None)).unwrap();
    conn.execute(
        "UPDATE task_rounds SET progress_json = 'not-json' WHERE task_id = ?1",
        params![id.as_str()],
    )
    .unwrap();
    let stats = load_round_stats(&conn, std::slice::from_ref(&id)).unwrap();
    assert_eq!(stats.get(&id).unwrap().known_steps, 2);
    assert_eq!(stats.get(&id).unwrap().completed_steps, 1);
    assert!(
        read_round_detail(&conn, &id, 1).is_err(),
        "the full projection still decodes the stored Progress document"
    );
}

#[test]
fn an_all_null_usage_row_stays_reported() {
    let (conn, id) = task_connection();
    insert_open_round(&conn, &id, 1, None, 100).unwrap();
    record_round_result(&conn, &id, 1, &report(20, None, Some(Usage::default()))).unwrap();
    let stats = load_round_stats(&conn, std::slice::from_ref(&id)).unwrap();
    assert_eq!(stats.get(&id).unwrap().usage, Some(Usage::default()));
}

#[test]
fn an_older_result_is_not_blocked_by_a_newer_usage() {
    let (conn, id) = task_connection();
    insert_open_round(&conn, &id, 1, None, 100).unwrap();
    let usage = protocol::Usage {
        input_tokens: Some(3),
        ..protocol::Usage::default()
    };
    record_round_result(&conn, &id, 1, &report(20, None, Some(usage))).unwrap();
    record_round_result(&conn, &id, 1, &report(10, Some("kept"), None)).unwrap();
    let detail = read_round_detail(&conn, &id, 1).unwrap();
    assert_eq!(detail.result.as_deref(), Some("kept"));
    assert_eq!(detail.summary.usage.unwrap().input_tokens, Some(3));
}

#[test]
fn latest_settlement_receipt_aggregates_across_multiple_settled_rounds() {
    let (conn, id) = task_connection();
    for (number, receipt) in [(1_i64, 1_400_i64), (2, 2_400), (3, 1_900)] {
        let started = number * 1_000;
        insert_open_round(&conn, &id, number as u32, None, started).unwrap();
        close_round(
            &conn,
            &id,
            number as u32,
            RoundEndReason::Idle,
            started + 500,
            receipt,
        )
        .unwrap();
    }
    let stats = load_round_stats(&conn, std::slice::from_ref(&id)).unwrap();
    let stats = stats.get(&id).expect("task statistics");
    assert_eq!(stats.settled, 3);
    assert_eq!(stats.settled_received_at_ms, Some(2_400));
    let rounds = read_rounds(&conn, &id, None, 20).unwrap().rounds;
    let receipts: Vec<Option<i64>> = rounds
        .iter()
        .map(|round| round.settled_received_at_ms)
        .collect();
    assert_eq!(
        receipts,
        vec![Some(1_400), Some(2_400), Some(1_900)],
        "the latest receipt is the maximum, not the last Round"
    );
}

#[test]
fn tool_metrics_round_trip_while_absent_fields_leave_stored_values_unchanged() {
    let (conn, id) = task_connection();
    insert_open_round(&conn, &id, 1, None, 100).unwrap();
    let mut open_metrics = report(20, None, None);
    open_metrics.tool_duration_ms = Some(400);
    open_metrics.tool_call_count = Some(3);
    open_metrics.tool_error_count = Some(1);
    assert!(matches!(
        record_round_result(&conn, &id, 1, &open_metrics),
        Err(StoreError::InvalidTransition)
    ));
    close_round(&conn, &id, 1, RoundEndReason::Idle, 600, 605).unwrap();
    record_round_result(&conn, &id, 1, &report(20, Some("final"), None)).unwrap();
    record_round_result(&conn, &id, 1, &open_metrics).unwrap();

    let detail = read_round_detail(&conn, &id, 1).unwrap();
    assert_eq!(detail.summary.tool_duration_ms, Some(400));
    assert_eq!(detail.summary.tool_call_count, Some(3));
    assert_eq!(detail.summary.tool_error_count, Some(1));

    // A later Result-only report leaves the stored tool metrics intact.
    record_round_result(&conn, &id, 1, &report(30, Some("updated"), None)).unwrap();
    let detail = read_round_detail(&conn, &id, 1).unwrap();
    assert_eq!(detail.result.as_deref(), Some("updated"));
    assert_eq!(detail.summary.tool_duration_ms, Some(400));
    assert_eq!(detail.summary.tool_call_count, Some(3));
    assert_eq!(detail.summary.tool_error_count, Some(1));

    // A later completion may correct a settled Round's metrics with a newer stamp.
    let mut corrected = report(35, None, None);
    corrected.tool_duration_ms = Some(350);
    corrected.tool_call_count = Some(4);
    corrected.tool_error_count = Some(1);
    record_round_result(&conn, &id, 1, &corrected).unwrap();
    let detail = read_round_detail(&conn, &id, 1).unwrap();
    assert_eq!(detail.summary.tool_duration_ms, Some(350));
    assert_eq!(detail.summary.tool_call_count, Some(4));
    assert_eq!(detail.summary.tool_error_count, Some(1));

    // A rejected partial triple or duration beyond the settled Round is InvalidInput.
    let mut partial = report(40, None, None);
    partial.tool_duration_ms = Some(1);
    assert!(matches!(
        record_round_result(&conn, &id, 1, &partial),
        Err(StoreError::InvalidInput(_))
    ));
    let mut too_long = report(40, None, None);
    too_long.tool_duration_ms = Some(501);
    too_long.tool_call_count = Some(1);
    too_long.tool_error_count = Some(0);
    assert!(matches!(
        record_round_result(&conn, &id, 1, &too_long),
        Err(StoreError::InvalidInput(_))
    ));
    let detail = read_round_detail(&conn, &id, 1).unwrap();
    assert_eq!(detail.summary.tool_duration_ms, Some(350));
}

#[test]
fn corrupt_progress_json_is_still_rejected_by_the_detail_reader() {
    let (conn, id) = task_connection();
    insert_open_round(&conn, &id, 1, None, 100).unwrap();
    write_progress(&conn, &id, 1, "{not json", summary(0, 0), 110, 120).unwrap();
    assert!(read_round_detail(&conn, &id, 1).is_err());
}

#[test]
fn exhausted_or_unreadable_round_numbers_never_restart_at_one() {
    let (conn, id) = task_connection();
    conn.execute(
        "INSERT INTO task_rounds(task_id,number,started_at_ms,ended_at_ms) VALUES (?1,?2,1,2)",
        params![id.as_str(), u32::MAX],
    )
    .unwrap();
    assert!(matches!(
        insert_open_round(&conn, &id, 1, None, 3),
        Err(StoreError::InvalidTransition)
    ));
    conn.execute("UPDATE task_rounds SET number = number + 1", [])
        .unwrap();
    assert!(matches!(
        insert_open_round(&conn, &id, 1, None, 3),
        Err(StoreError::Sqlite(_))
    ));
    assert!(open_round(&conn, &id).unwrap().is_none());
}
