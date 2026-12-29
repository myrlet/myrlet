use super::*;

fn persisted_payload(database: &std::path::Path, task_id: &str, seq: u64) -> (usize, String) {
    let conn = rusqlite::Connection::open(database).unwrap();
    let (length, payload): (i64, String) = conn
        .query_row(
            "SELECT length(CAST(payload_json AS BLOB)), payload_json FROM task_activity \
             WHERE task_id = ?1 AND seq = ?2",
            rusqlite::params![task_id, seq as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    (length as usize, payload)
}

fn tool_item(seq: u64, output: String, input: Option<serde_json::Value>) -> ActivityItem {
    let mut item = tool_call(seq, ActivityStatus::Completed);
    if let ActivityData::ToolCall(data) = &mut item.data {
        data.name = "Bash".into();
        data.input = input;
        data.output = Some(output);
        data.truncated = None;
        data.original_bytes = None;
    }
    item
}

#[tokio::test]
async fn oversized_reasoning_text_is_bounded_before_payload_json_persistence() {
    let home = tempfile::tempdir().unwrap();
    let database = home.path().join("hub/hub.sqlite");
    let store = HubStore::open(&database).unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("bounded-reasoning"), "bounded-reasoning").await;

    let oversized = format!("HEAD{}TAIL", "x".repeat(20 * 1024));
    let mut item = ActivityItem::new(
        0,
        ActivityData::Reasoning(ReasoningData {
            status: ActivityStatus::Completed,
            text: Some(oversized.clone()),
            display_summary: Some("plan".into()),
            duration_ms: Some(12),
            estimated_tokens: Some(40),
        }),
    );
    item.round_number = Some(1);
    let receipt = store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![item.clone()]),
            T0,
        )
        .await
        .unwrap();
    assert!(receipt.0.changed);
    assert_eq!(receipt.0.stored, 1);

    let (length, payload) = persisted_payload(&database, record.id.as_str(), 0);
    assert!(
        length <= 8 * 1024,
        "persisted reasoning payload is {length} bytes"
    );
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    assert_eq!(stored.round_number, Some(1));
    let ActivityData::Reasoning(data) = &stored.data else {
        panic!("stored reasoning item");
    };
    let preview = data.text.as_deref().expect("bounded reasoning text");
    assert!(preview.len() <= protocol::MAX_REASONING_TEXT_BYTES);
    assert!(preview.starts_with("HEAD"));
    assert!(preview.ends_with("TAIL"));
    assert_eq!(
        preview.matches("\n... [truncated ").count(),
        1,
        "{preview:?}"
    );
    assert_eq!(data.display_summary.as_deref(), Some("plan"));

    // The read path returns the same bounded item, and replaying the raw oversized item is a
    // no-op rather than re-marking or rewriting the row.
    let page = store
        .task_activity(record.id.clone(), None, 10)
        .await
        .unwrap();
    let ActivityData::Reasoning(page_data) = &page.items[0].data else {
        panic!("read reasoning item");
    };
    assert_eq!(page_data.text, data.text);
    let replay = store
        .record_activity(worker(), record.id.clone(), activity(vec![item]), T0 + 1)
        .await
        .unwrap();
    assert!(!replay.0.changed, "bounded replay is a no-op");

    // Multi-byte text remains valid UTF-8 and JSON escaping still respects the 8 KiB bound.
    let multibyte = format!("HEAD{}TAIL", "汉字🙂\u{1b}".repeat(2_500));
    let multibyte_item = ActivityItem::new(
        1,
        ActivityData::Reasoning(ReasoningData {
            status: ActivityStatus::Completed,
            text: Some(multibyte),
            display_summary: None,
            duration_ms: None,
            estimated_tokens: None,
        }),
    );
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![multibyte_item]),
            T0 + 2,
        )
        .await
        .unwrap();
    let (length, payload) = persisted_payload(&database, record.id.as_str(), 1);
    assert!(
        length <= 8 * 1024,
        "escaped multibyte payload is {length} bytes"
    );
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    let ActivityData::Reasoning(data) = &stored.data else {
        panic!("stored multibyte reasoning item");
    };
    let preview = data.text.as_deref().expect("multibyte preview");
    assert!(preview.len() <= protocol::MAX_REASONING_TEXT_BYTES);
    assert!(preview.starts_with("HEAD"));
    assert!(preview.ends_with("TAIL"));
    assert_eq!(
        preview.matches("\n... [truncated ").count(),
        1,
        "{preview:?}"
    );

    // Non-text fields alone can exceed the budget: store the canonical omitted placeholder
    // while preserving the immutable Round attribution and original encoded size.
    let mut over = ActivityItem::new(
        2,
        ActivityData::Reasoning(ReasoningData {
            status: ActivityStatus::Completed,
            text: Some("short".into()),
            display_summary: Some("S".repeat(12 * 1024)),
            duration_ms: None,
            estimated_tokens: None,
        }),
    );
    over.round_number = Some(2);
    let original_payload_bytes = serde_json::to_string(&over).unwrap().len() as u64;
    store
        .record_activity(worker(), record.id.clone(), activity(vec![over]), T0 + 3)
        .await
        .unwrap();
    let (length, payload) = persisted_payload(&database, record.id.as_str(), 2);
    assert!(
        length <= 8 * 1024,
        "omitted reasoning payload is {length} bytes"
    );
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    assert_eq!(
        stored.data,
        ActivityData::Omitted(protocol::OmittedData {
            omitted_bytes: original_payload_bytes,
        })
    );
    assert_eq!(stored.round_number, Some(2));
}

#[tokio::test]
async fn oversized_tool_output_is_bounded_before_payload_json_persistence() {
    let home = tempfile::tempdir().unwrap();
    let database = home.path().join("hub/hub.sqlite");
    let store = HubStore::open(&database).unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("bounded-tool"), "bounded-tool").await;
    let oversized = format!("HEAD{}TAIL", "x".repeat(120 * 1024));
    let original_len = oversized.len() as u64;
    let mut item = tool_call(0, ActivityStatus::Completed);
    if let ActivityData::ToolCall(data) = &mut item.data {
        data.name = "Bash".into();
        data.output = Some(oversized.clone());
        data.truncated = None;
        data.original_bytes = None;
    }

    // Directly upload an unbounded payload, as an older or buggy Worker could.
    let receipt = store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![item.clone()]),
            T0,
        )
        .await
        .unwrap();
    assert!(receipt.0.changed);
    assert_eq!(receipt.0.stored, 1);

    let (payload_len, payload) = persisted_payload(&database, record.id.as_str(), 0);
    assert!(
        payload_len <= 8 * 1024,
        "persisted payload_json is {payload_len} bytes"
    );
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    let ActivityData::ToolCall(data) = &stored.data else {
        panic!("stored tool call");
    };
    let preview = data.output.as_deref().expect("bounded output");
    assert!(preview.len() <= protocol::MAX_TOOL_OUTPUT_PREVIEW_BYTES);
    assert!(preview.starts_with("HEAD"));
    assert!(preview.ends_with("TAIL"));
    assert!(preview.contains("\n... [truncated "), "{preview:?}");
    assert_eq!(data.truncated, Some(true));
    assert_eq!(data.original_bytes, Some(original_len));

    // The read path returns the same bounded preview, and replaying the raw item is a no-op.
    let page = store
        .task_activity(record.id.clone(), None, 10)
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    let ActivityData::ToolCall(page_data) = &page.items[0].data else {
        panic!("read tool call");
    };
    assert_eq!(page_data.output, data.output);
    assert_eq!(page_data.truncated, Some(true));
    assert_eq!(page_data.original_bytes, Some(original_len));

    let replay = store
        .record_activity(worker(), record.id, activity(vec![item]), T0 + 1)
        .await
        .unwrap();
    assert!(!replay.0.changed, "bounded replay is a no-op");
}

#[tokio::test]
async fn escaped_tool_output_and_large_input_stay_within_serialized_payload_budget() {
    let home = tempfile::tempdir().unwrap();
    let database = home.path().join("hub/hub.sqlite");
    let store = HubStore::open(&database).unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("escape-budget"), "escape-budget").await;

    // (a) An older/buggy Worker uploads an unbounded high-escape control-character output.
    let control = format!("HEAD{}TAIL", "\u{1b}".repeat(120_000));
    let control_len = control.len() as u64;
    assert!(control_len > 100 * 1024);
    let mut bogus = tool_item(0, control, None);
    bogus.round_number = Some(1);
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![bogus.clone()]),
            T0,
        )
        .await
        .unwrap();
    let (length, payload) = persisted_payload(&database, record.id.as_str(), 0);
    assert!(length <= 8 * 1024, "escaped payload is {length} bytes");
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    let ActivityData::ToolCall(data) = &stored.data else {
        panic!("tool call");
    };
    let preview = data.output.as_deref().expect("preview");
    assert!(preview.len() <= protocol::MAX_TOOL_OUTPUT_PREVIEW_BYTES);
    assert!(preview.starts_with("HEAD"));
    assert!(preview.ends_with("TAIL"));
    assert_eq!(preview.matches("[truncated ").count(), 1, "{preview:?}");
    assert_eq!(data.truncated, Some(true));
    assert_eq!(data.original_bytes, Some(control_len));
    assert_eq!(stored.round_number, Some(1));

    // (b) A Worker-bounded preview whose JSON escaping still exceeds 8 KiB is re-shrunk by
    // the Hub without double-marking and keeps the true original byte count.
    let quoted = format!("HEAD{}TAIL", "\"\n".repeat(50_000));
    let quoted_len = quoted.len() as u64;
    let mut worker_preview = tool_item(1, quoted, None);
    if let ActivityData::ToolCall(data) = &mut worker_preview.data {
        data.bound_output_preview();
    }
    assert!(
        serde_json::to_string(&worker_preview).unwrap().len() > 8 * 1024,
        "the escaped Worker preview must actually exceed the persistence budget"
    );
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![worker_preview.clone()]),
            T0 + 1,
        )
        .await
        .unwrap();
    let (length, payload) = persisted_payload(&database, record.id.as_str(), 1);
    assert!(
        length <= 8 * 1024,
        "escaped preview payload is {length} bytes"
    );
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    let ActivityData::ToolCall(data) = &stored.data else {
        panic!("tool call");
    };
    let preview = data.output.as_deref().expect("preview");
    assert!(preview.starts_with("HEAD"));
    assert!(preview.ends_with("TAIL"));
    assert_eq!(preview.matches("[truncated ").count(), 1, "{preview:?}");
    assert_eq!(data.truncated, Some(true));
    assert_eq!(data.original_bytes, Some(quoted_len));

    // (c) A large non-output input is retained while the escaped output preview shrinks to fit.
    let input = serde_json::json!({"command": "x".repeat(6_000)});
    let escaped = format!("HEAD{}TAIL", "\u{1b}".repeat(120_000));
    let escaped_len = escaped.len() as u64;
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![tool_item(2, escaped, Some(input.clone()))]),
            T0 + 2,
        )
        .await
        .unwrap();
    let (length, payload) = persisted_payload(&database, record.id.as_str(), 2);
    assert!(length <= 8 * 1024, "large-input payload is {length} bytes");
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    let ActivityData::ToolCall(data) = &stored.data else {
        panic!("large input must keep the tool call, not omit it");
    };
    assert_eq!(data.input, Some(input));
    let preview = data.output.as_deref().expect("shrunk preview");
    assert!(preview.starts_with("HEAD"));
    assert!(preview.ends_with("TAIL"));
    assert_eq!(preview.matches("[truncated ").count(), 1, "{preview:?}");
    assert_eq!(data.truncated, Some(true));
    assert_eq!(data.original_bytes, Some(escaped_len));

    // (d) When non-output fields alone exceed 8 KiB, the canonical omitted placeholder is
    // stored with the original encoded byte count and immutable Round attribution.
    let huge_input = serde_json::json!({"command": "y".repeat(20 * 1024)});
    let mut over = tool_item(
        3,
        format!("HEAD{}TAIL", "\u{1b}".repeat(120_000)),
        Some(huge_input),
    );
    over.round_number = Some(2);
    let original_payload_bytes = serde_json::to_string(&over).unwrap().len() as u64;
    store
        .record_activity(worker(), record.id.clone(), activity(vec![over]), T0 + 3)
        .await
        .unwrap();
    let (length, payload) = persisted_payload(&database, record.id.as_str(), 3);
    assert!(
        length <= 8 * 1024,
        "omitted placeholder payload is {length} bytes"
    );
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    assert_eq!(
        stored.data,
        ActivityData::Omitted(protocol::OmittedData {
            omitted_bytes: original_payload_bytes,
        })
    );
    assert_eq!(stored.round_number, Some(2));
    let page = store
        .task_activity(record.id.clone(), None, 10)
        .await
        .unwrap();
    assert!(matches!(
        &page.items[3].data,
        ActivityData::Omitted(data) if data.omitted_bytes == original_payload_bytes
    ));
    assert_eq!(page.items[3].round_number, Some(2));

    // Replaying the normalized raw uploads is a no-op (no double marker or rewrite).
    let replay = store
        .record_activity(worker(), record.id, activity(vec![bogus]), T0 + 4)
        .await
        .unwrap();
    assert!(!replay.0.changed);
}

#[tokio::test]
async fn narrow_preview_budget_window_keeps_output_instead_of_clearing_it() {
    let home = tempfile::tempdir().unwrap();
    let database = home.path().join("hub/hub.sqlite");
    let store = HubStore::open(&database).unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("narrow-window"), "narrow-window").await;

    let large = format!("HEAD{}TAIL", "a".repeat(120_000));
    let mut probe = tool_item(0, large.clone(), Some(serde_json::json!({"command": ""})));
    let minimum = if let ActivityData::ToolCall(data) = &mut probe.data {
        data.bound_output_preview();
        let minimum = data
            .minimum_output_preview_budget()
            .expect("preview marker budget");
        assert!(data.fit_output_preview(minimum));
        minimum
    } else {
        panic!("tool call");
    };
    let minimal_payload = serde_json::to_string(&probe).unwrap().len();
    assert!(minimal_payload + 11 < 8 * 1024);
    // Leave only an 11-byte raw-level window above the marker minimum: the old search
    // misread the below-minimum `false` as "budget too large" and cleared the output.
    let filler = 8 * 1024 - minimal_payload - 11;
    let item = tool_item(
        0,
        large.clone(),
        Some(serde_json::json!({"command": "x".repeat(filler)})),
    );
    assert!(minimum > 0);

    store
        .record_activity(worker(), record.id.clone(), activity(vec![item]), T0)
        .await
        .unwrap();
    let (length, payload) = persisted_payload(&database, record.id.as_str(), 0);
    assert!(length <= 8 * 1024, "payload is {length} bytes");
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    let ActivityData::ToolCall(data) = &stored.data else {
        panic!("narrow window must keep the tool call");
    };
    let preview = data
        .output
        .as_deref()
        .expect("narrow window must retain an output preview, not clear it");
    assert!(preview.starts_with("HEAD"), "{preview:?}");
    assert!(preview.ends_with("TAIL"), "{preview:?}");
    assert_eq!(preview.matches("[truncated ").count(), 1, "{preview:?}");
    assert_eq!(data.truncated, Some(true));
    assert_eq!(data.original_bytes, Some(large.len() as u64));
}
