use super::*;

#[test]
fn incompletely_observed_tool_ranges_report_unknown_instead_of_zero() {
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    // An older checkpoint at a nonzero offset cannot reconstruct earlier tool bytes.
    let (_temp, events) = event_path();
    append(
        &events,
        &json!({"type":"tool_execution_end","toolCallId":"t1","toolName":"bash","durationMs":5}),
    );
    let len = std::fs::metadata(&events).unwrap().len();
    let old_checkpoint = ActivityCheckpoint {
        offset: len,
        rounds: vec![ActivityRoundCollector {
            task_id: task.clone(),
            round_number: 1,
            start_offset: 0,
            end_offset: Some(len),
        }],
        ..ActivityCheckpoint::fresh()
    };
    let mut old = ActivityTailer::new(HarnessKind::Pi, old_checkpoint).with_task_id(task.clone());
    assert!(old.settled_tool_metrics().is_empty());

    // Bytes parsed before the Begin boundary arrived cannot prove Round tool metrics.
    let boundaries = Arc::new(RoundBoundaryStore::new());
    let mut early = fresh_tailer(HarnessKind::Pi)
        .with_task_id(task.clone())
        .with_boundaries(boundaries.clone());
    let _ = early.poll(&events);
    boundaries.begin(task.clone(), 1, 0);
    boundaries.settle(&task, 1, len);
    assert!(early.settled_tool_metrics().is_empty());

    // An omitted oversized record inside a closed Round also makes its tool range unknown.
    let (_temp, huge) = event_path();
    let task2 = protocol::TaskId::new("ABCDEFGHJKMNPQRT").unwrap();
    let boundaries = Arc::new(RoundBoundaryStore::new());
    boundaries.begin(task2.clone(), 1, 0);
    let line = format!("{}\n", "x".repeat(POLL_READ_LIMIT as usize + 8));
    write_events(&huge, line);
    let len = std::fs::metadata(&huge).unwrap().len();
    boundaries.settle(&task2, 1, len);
    let mut oversized = fresh_tailer(HarnessKind::Pi)
        .with_task_id(task2)
        .with_boundaries(boundaries);
    let _ = oversized.poll(&huge);
    let _ = oversized.poll(&huge);
    assert!(oversized.settled_tool_metrics().is_empty());
}

#[test]
fn restart_completion_uses_the_open_items_start_timestamp_for_duration() {
    let (_temp, events) = event_path();
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    let boundaries = Arc::new(RoundBoundaryStore::new());
    boundaries.begin(task.clone(), 1, 0);
    append(
        &events,
        &json!({"type":"assistant","timestamp":"2026-12-19T12:00:00Z","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep"}}
        ]},"parent_tool_use_id":null,"uuid":"u1"}),
    );
    let mut first = fresh_tailer(HarnessKind::Claude)
        .with_task_id(task.clone())
        .with_boundaries(boundaries.clone());
    let _ = first.poll(&events);
    let checkpoint = first.checkpoint();
    let round_end = std::fs::metadata(&events).unwrap().len();
    boundaries.settle(&task, 1, round_end);
    append(
        &events,
        &json!({"type":"user","timestamp":"2026-12-19T12:00:00.250Z","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":"done","is_error":false}
        ]},"parent_tool_use_id":null,"uuid":"u2"}),
    );
    let len = std::fs::metadata(&events).unwrap().len();
    let mut resumed = ActivityTailer::new(HarnessKind::Claude, checkpoint)
        .with_task_id(task)
        .with_boundaries(boundaries);
    let batch = resumed.poll(&events);
    let completion = batch
        .items
        .iter()
        .find(|item| item.seq == 0)
        .expect("completed tool item");
    assert!(matches!(
        &completion.data,
        ActivityData::ToolCall(data)
            if data.status == ActivityStatus::Completed
                && data.duration_ms == Some(250)
    ));
    assert!(len > round_end);
    assert_eq!(
        resumed.settled_tool_metrics(),
        vec![(
            1,
            RoundToolMetrics {
                duration_ms: 250,
                call_count: 1,
                error_count: 0,
            },
        )]
    );
}

#[test]
fn completed_tool_calls_accumulate_per_round_and_clamp_to_the_round_duration() {
    let (_temp, events) = event_path();
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    let boundaries = Arc::new(RoundBoundaryStore::new());
    boundaries.begin(task.clone(), 1, 0);
    let write = |values: &[serde_json::Value]| {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&events)
            .unwrap();
        for value in values {
            writeln!(file, "{value}").unwrap();
        }
    };
    write(&[
        json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{}}),
        json!({"type":"tool_execution_end","toolCallId":"t1","toolName":"bash",
               "result":{"content":[{"type":"text","text":"ok"}]},
               "isError":false,"durationMs":120}),
        json!({"type":"tool_execution_start","toolCallId":"t2","toolName":"bash","args":{}}),
        json!({"type":"tool_execution_end","toolCallId":"t2","toolName":"bash",
               "result":{"content":[{"type":"text","text":"bad"}]},
               "isError":true,"durationMs":80}),
    ]);
    let round_one_end = std::fs::metadata(&events).unwrap().len();
    boundaries.settle(&task, 1, round_one_end);
    boundaries.begin(task.clone(), 2, round_one_end);
    write(&[
        json!({"type":"tool_execution_start","toolCallId":"t3","toolName":"bash","args":{}}),
        json!({"type":"tool_execution_end","toolCallId":"t3","toolName":"bash",
               "result":{"content":[{"type":"text","text":"ok"}]},
               "isError":false,"durationMs":50}),
    ]);
    boundaries.settle(&task, 2, std::fs::metadata(&events).unwrap().len());

    let mut tailer = fresh_tailer(HarnessKind::Pi)
        .with_task_id(task.clone())
        .with_boundaries(boundaries);
    let _ = tailer.poll(&events);
    let raw = tailer.settled_tool_metrics();
    assert_eq!(
        raw,
        vec![
            (
                1,
                RoundToolMetrics {
                    duration_ms: 200,
                    call_count: 2,
                    error_count: 1,
                },
            ),
            (
                2,
                RoundToolMetrics {
                    duration_ms: 50,
                    call_count: 1,
                    error_count: 0,
                },
            ),
        ],
        "completed tool calls accumulate per Round with errors counted separately"
    );
    assert_eq!(
        raw[0].1.clamp_duration_to(150),
        RoundToolMetrics {
            duration_ms: 150,
            call_count: 2,
            error_count: 1,
        },
        "concurrent tool durations clamp to the settled Round duration"
    );

    let restored = persist_checkpoint(&tailer.checkpoint());
    let mut resumed = ActivityTailer::new(HarnessKind::Pi, restored).with_task_id(task);
    assert_eq!(
        resumed.settled_tool_metrics(),
        raw,
        "restart preserves per-Round tool counters without re-reading old bytes"
    );
}
