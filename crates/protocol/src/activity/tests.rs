use super::*;
use crate::inventory::ExecutorKind;

fn completed_reasoning(text: impl Into<String>) -> ReasoningData {
    ReasoningData {
        status: ActivityStatus::Completed,
        text: Some(text.into()),
        display_summary: None,
        duration_ms: None,
        estimated_tokens: None,
    }
}

fn completed_tool(name: &str, output: Option<String>) -> ToolCallData {
    ToolCallData {
        status: ActivityStatus::Completed,
        duration_ms: None,
        is_error: None,
        progress: None,
        name: name.into(),
        category: None,
        input: None,
        output,
        truncated: None,
        original_bytes: None,
    }
}

#[test]
fn message_round_trips_with_the_kind_selected_payload() {
    let mut message = ActivityItem::new(
        0,
        ActivityData::Message(MessageData {
            role: MessageRole::Assistant,
            status: ActivityStatus::Completed,
            text: "I will update the config.".into(),
            is_synthetic: None,
        }),
    );
    message.source_type = Some("assistant".into());
    let value = serde_json::to_value(&message).unwrap();
    assert_eq!(value["seq"], 0);
    assert_eq!(value["kind"], "message");
    assert_eq!(value["data"]["role"], "assistant");
    assert_eq!(value["data"]["status"], "completed");
    assert_eq!(value["data"]["text"], "I will update the config.");
    assert!(value["data"].get("isSynthetic").is_none());
    assert_eq!(
        serde_json::from_value::<ActivityItem>(value).unwrap(),
        message
    );
}

#[test]
fn reasoning_text_and_provider_summary_are_independent_optional_fields() {
    let item = ActivityItem::new(
        0,
        ActivityData::Reasoning(ReasoningData {
            display_summary: Some("provider summary".into()),
            ..completed_reasoning("emitted thinking body")
        }),
    );
    let value = serde_json::to_value(&item).unwrap();
    assert_eq!(value["data"]["text"], "emitted thinking body");
    assert_eq!(value["data"]["displaySummary"], "provider summary");
    assert_eq!(serde_json::from_value::<ActivityItem>(value).unwrap(), item);

    let text_only = ActivityItem::new(1, ActivityData::Reasoning(completed_reasoning("text only")));
    let value = serde_json::to_value(&text_only).unwrap();
    assert_eq!(value["data"]["text"], "text only");
    assert!(value["data"].get("displaySummary").is_none());
}

#[test]
fn unknown_keeps_its_source_and_count() {
    let with_source = serde_json::json!({
        "seq": 3,
        "kind": "unknown",
        "sourceType": "new_event",
        "data": { "count": 2 },
    });
    let item: ActivityItem = serde_json::from_value(with_source).unwrap();
    assert_eq!(item.source_type.as_deref(), Some("new_event"));
    assert_eq!(item.data, ActivityData::Unknown(UnknownData { count: 2 }));
}

#[test]
fn activity_items_carry_optional_round_provenance() {
    let mut message = ActivityItem::new(
        0,
        ActivityData::Message(MessageData {
            role: MessageRole::Assistant,
            status: ActivityStatus::Completed,
            text: "hello".into(),
            is_synthetic: None,
        }),
    );
    let value = serde_json::to_value(&message).unwrap();
    assert!(
        value.get("roundNumber").is_none(),
        "unknown Round is omitted rather than guessed"
    );

    message.round_number = Some(2);
    let value = serde_json::to_value(&message).unwrap();
    assert_eq!(value["roundNumber"], 2);
    assert_eq!(
        serde_json::from_value::<ActivityItem>(value).unwrap(),
        message
    );

    let mut null_round = serde_json::to_value(&message).unwrap();
    null_round.as_object_mut().unwrap().remove("roundNumber");
    null_round["roundNumber"] = serde_json::Value::Null;
    let parsed: ActivityItem = serde_json::from_value(null_round).unwrap();
    assert_eq!(parsed.round_number, None, "null means unknown");

    let mut zero = serde_json::to_value(&message).unwrap();
    zero["roundNumber"] = serde_json::json!(0);
    let parsed: ActivityItem = serde_json::from_value(zero).unwrap();
    assert!(parsed.validate_round_number().is_err());
}

#[test]
fn activity_items_expose_source_and_hub_receipt_time_independently() {
    let mut item = ActivityItem::new(
        0,
        ActivityData::Message(MessageData {
            role: MessageRole::Assistant,
            status: ActivityStatus::Completed,
            text: "hello".into(),
            is_synthetic: None,
        }),
    );
    let unknown = serde_json::to_value(&item).unwrap();
    assert!(unknown.get("timestampMs").is_none());
    assert!(unknown.get("receivedAtMs").is_none());

    item.timestamp_ms = Some(1_797_120_311_000);
    item.received_at_ms = Some(1_797_120_311_500);
    let value = serde_json::to_value(&item).unwrap();
    assert_eq!(value["timestampMs"], 1_797_120_311_000i64);
    assert_eq!(value["receivedAtMs"], 1_797_120_311_500i64);
    assert_eq!(serde_json::from_value::<ActivityItem>(value).unwrap(), item);

    // Workers may not supply the Hub-assigned receipt; the store rejects it at upload.
    assert!(item.validate_received_at_ms().is_err());
    item.received_at_ms = None;
    assert!(item.validate_received_at_ms().is_ok());
    assert!(item.timestamp_ms.is_some());
}

#[test]
fn output_is_the_canonical_final_output_kind() {
    let output = ActivityItem::new(
        8,
        ActivityData::Output(OutputData {
            text: "complete final answer".into(),
        }),
    );
    let value = serde_json::to_value(&output).unwrap();
    assert_eq!(value["kind"], "output");
    assert_eq!(value["data"]["text"], "complete final answer");
    assert_eq!(
        serde_json::from_value::<ActivityItem>(value).unwrap(),
        output
    );
    // It shares the existing Activity text bound.
    assert_eq!(crate::MAX_OUTPUT_TEXT_BYTES, 64 * 1024);
}

#[test]
fn an_oversized_item_placeholder_replaces_data_for_any_kind() {
    let item = ActivityItem::omitted(7, 3_000_000);
    assert!(item.is_omitted());
    let value = serde_json::to_value(&item).unwrap();
    assert_eq!(value["data"]["omittedBytes"], 3_000_000u64);
    assert_eq!(serde_json::from_value::<ActivityItem>(value).unwrap(), item);
}

#[test]
fn kind_and_payload_must_agree_and_unknown_fields_are_rejected() {
    let mismatched = serde_json::json!({
        "seq": 0,
        "kind": "message",
        "data": { "files": [] },
    });
    assert!(serde_json::from_value::<ActivityItem>(mismatched).is_err());
    let extra = serde_json::json!({
        "seq": 0,
        "kind": "error",
        "data": { "text": "x" },
        "timestampMs": 1,
        "unexpected": true,
    });
    assert!(serde_json::from_value::<ActivityItem>(extra).is_err());
    let extra_data = serde_json::json!({
        "seq": 0,
        "kind": "error",
        "data": { "text": "x", "surprise": 1 },
    });
    assert!(serde_json::from_value::<ActivityItem>(extra_data).is_err());
}

#[test]
fn every_payload_serializes_under_only_the_documented_data_key() {
    let cases = vec![
        ActivityItem::new(
            0,
            ActivityData::Lifecycle(LifecycleData {
                scope: LifecycleScope::Session,
                phase: LifecyclePhase::Start,
                stop_reason: None,
                will_retry: None,
                aborted: None,
            }),
        ),
        ActivityItem::new(
            1,
            ActivityData::Reasoning(ReasoningData {
                display_summary: Some("thought".into()),
                duration_ms: Some(5),
                ..completed_reasoning("reasoning body")
            }),
        ),
        ActivityItem::new(
            4,
            ActivityData::ToolCall(ToolCallData {
                input: Some(serde_json::json!({"url":"https://example.com"})),
                ..completed_tool("WebFetch", Some("ok".into()))
            }),
        ),
        ActivityItem::new(
            5,
            ActivityData::BackgroundTask(BackgroundTaskData {
                task_id: "t1".into(),
                status: ActivityStatus::Running,
                description: Some("build".into()),
                reported_status: None,
                summary: None,
                duration_ms: None,
            }),
        ),
        ActivityItem::new(
            6,
            ActivityData::Notification(NotificationData {
                text: "published".into(),
                action: Some("published".into()),
                provider: Some("github".into()),
                identifier: Some("pr-1".into()),
                url: Some("https://example.com/pr/1".into()),
            }),
        ),
        ActivityItem::new(
            7,
            ActivityData::Error(ErrorData {
                text: "boom".into(),
                code: Some("E1".into()),
            }),
        ),
        ActivityItem::new(8, ActivityData::Unknown(UnknownData { count: 1 })),
    ];
    // `unknown` always carries the native source type it could not project.
    let mut cases = cases;
    cases[6].source_type = Some("new_event".into());
    for item in &cases {
        let value = serde_json::to_value(item).unwrap();
        assert!(value.get("data").unwrap().is_object(), "{value}");
        assert_eq!(
            &serde_json::from_value::<ActivityItem>(value).unwrap(),
            item
        );
    }
    // The tool facts are inlined in `data`, not nested under a `tool` key.
    let call = &cases[2];
    let value = serde_json::to_value(call).unwrap();
    assert_eq!(value["data"]["status"], "completed");
    assert!(value["data"].get("tool").is_none());
}

#[test]
fn tool_call_category_is_optional_and_preserves_native_name() {
    let legacy: ActivityItem = serde_json::from_value(serde_json::json!({
        "seq": 0,
        "kind": "toolCall",
        "data": { "status": "completed", "name": "Bash" },
    }))
    .unwrap();
    let ActivityData::ToolCall(legacy_data) = &legacy.data else {
        panic!("toolCall payload");
    };
    assert_eq!(legacy_data.name, "Bash");
    assert_eq!(legacy_data.category, None);
    assert!(
        serde_json::to_value(&legacy).unwrap()["data"]
            .get("category")
            .is_none(),
        "an unknown category stays omitted rather than serializing as null"
    );

    for (category, token) in [
        (ToolCallCategory::Shell, "shell"),
        (ToolCallCategory::Read, "read"),
        (ToolCallCategory::Edit, "edit"),
        (ToolCallCategory::Write, "write"),
        (ToolCallCategory::Mcp, "mcp"),
        (ToolCallCategory::Other, "other"),
    ] {
        let item = ActivityItem::new(
            1,
            ActivityData::ToolCall(ToolCallData {
                category: Some(category),
                ..completed_tool("native-tool-name", None)
            }),
        );
        let value = serde_json::to_value(&item).unwrap();
        assert_eq!(value["data"]["category"], token);
        assert_eq!(value["data"]["name"], "native-tool-name");
        assert_eq!(serde_json::from_value::<ActivityItem>(value).unwrap(), item);
    }
}

#[test]
fn usage_accumulates_without_turning_unknown_into_zero() {
    let mut total = Usage::default();
    total.accumulate(&Usage {
        input_tokens: Some(3),
        output_tokens: None,
        cache_read_tokens: Some(1),
        cache_write_tokens: None,
        reasoning_tokens: None,
    });
    total.accumulate(&Usage {
        input_tokens: Some(4),
        output_tokens: Some(2),
        cache_read_tokens: None,
        cache_write_tokens: None,
        reasoning_tokens: Some(9),
    });
    assert_eq!(total.input_tokens, Some(7));
    assert_eq!(total.output_tokens, Some(2));
    assert_eq!(total.cache_read_tokens, Some(1));
    assert_eq!(total.cache_write_tokens, None);
    assert_eq!(total.reasoning_tokens, Some(9));
}

#[test]
fn run_record_round_trips_without_usage() {
    let run = RunRecord {
        executor_kind: ExecutorKind::Codex,
        model: None,
        session_id: Some("thread_1".into()),
        started_at_ms: Some(1_764_070_000_000),
        ended_at_ms: Some(1_764_070_060_000),
        end_outcome: Some(crate::RunEndOutcome::Failed),
    };
    let value = serde_json::to_value(run.clone()).unwrap();
    assert_eq!(value["executorKind"], "codex");
    assert!(value["model"].is_null());
    assert_eq!(value["endOutcome"], "failed");
    assert!(
        value.get("usage").is_none(),
        "Usage is normalized per Round, never on the Task run record"
    );
    assert_eq!(serde_json::from_value::<RunRecord>(value).unwrap(), run);
    assert!(serde_json::from_str::<Usage>(r#"{"inputTokens":1,"costUsd":0.1}"#).is_err());

    // An absent outcome is omitted on the wire and reads back as `None`, so a historical
    // record without the field stays readable.
    let mut absent = run.clone();
    absent.end_outcome = None;
    let value = serde_json::to_value(&absent).unwrap();
    assert!(value.get("endOutcome").is_none(), "absent is omitted");
    assert_eq!(serde_json::from_value::<RunRecord>(value).unwrap(), absent);
}

#[test]
fn upload_body_defaults_items_and_round_trips() {
    let upload: ActivityUploadRequest = serde_json::from_str("{}").unwrap();
    assert!(upload.items.is_empty());
    assert!(upload.run.is_none());
    assert!(serde_json::from_str::<ActivityUploadRequest>(r#"{"summary":"done"}"#).is_err());
    assert!(serde_json::from_str::<ActivityUploadRequest>(r#"{"unknownField":"d"}"#).is_err());
}

#[test]
fn activity_page_and_receipt_serialize_camel_case() {
    let page = ActivityPage {
        task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        items: vec![ActivityItem::new(
            0,
            ActivityData::Message(MessageData {
                role: MessageRole::Assistant,
                status: ActivityStatus::Completed,
                text: "hello".into(),
                is_synthetic: None,
            }),
        )],
        next_seq: Some(1),
        truncated: true,
    };
    let value = serde_json::to_value(&page).unwrap();
    assert_eq!(value["taskId"], "ABCDEFGHJKMNPQRS");
    assert_eq!(value["nextSeq"], 1);
    assert_eq!(value["truncated"], true);
    let receipt = ActivityUploadReceipt {
        task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        stored: 3,
        changed: true,
    };
    assert_eq!(
        serde_json::to_value(receipt).unwrap(),
        serde_json::json!({ "taskId": "ABCDEFGHJKMNPQRS", "stored": 3, "changed": true })
    );
}

#[test]
fn usage_accumulation_keeps_unknowns_apart_from_observed_zeroes_and_reasoning_is_a_subset() {
    // Claude turn: a measured zero cache field stays zero and an unreported reasoning
    // field stays null.
    let mut total = Usage {
        input_tokens: Some(10),
        output_tokens: Some(2),
        cache_read_tokens: Some(0),
        cache_write_tokens: Some(1),
        reasoning_tokens: None,
    };
    // Codex turn: output already includes its reasoning tokens; `reasoningTokens` is a
    // detail, so it is never added to `outputTokens` a second time.
    total.accumulate(&Usage {
        input_tokens: Some(5),
        output_tokens: Some(30),
        cache_read_tokens: Some(4),
        cache_write_tokens: Some(0),
        reasoning_tokens: Some(7),
    });
    assert_eq!(total.input_tokens, Some(15));
    assert_eq!(
        total.output_tokens,
        Some(32),
        "reasoning is not added again"
    );
    assert_eq!(total.cache_read_tokens, Some(4));
    assert_eq!(total.cache_write_tokens, Some(1));
    assert_eq!(total.reasoning_tokens, Some(7));

    // Pi reports only what it emits: absent stays null rather than becoming zero.
    total.accumulate(&Usage {
        input_tokens: Some(1),
        output_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        reasoning_tokens: None,
    });
    assert_eq!(total.input_tokens, Some(16));
    assert_eq!(total.output_tokens, Some(32));
    assert_eq!(total.reasoning_tokens, Some(7));
}

#[test]
fn tool_output_preview_is_utf8_safe_head_and_tail_bounded_with_metadata() {
    let mut small = completed_tool("Bash", Some("short output".into()));
    small.bound_output_preview();
    assert_eq!(small.output.as_deref(), Some("short output"));
    assert_eq!(small.truncated, None);
    assert_eq!(small.original_bytes, None);

    let head = "HEAD-".to_owned() + &"a".repeat(4000);
    let tail = "b".repeat(4000) + "-TAIL";
    // Multibyte characters straddle both cut points; the result must stay valid UTF-8.
    let original = format!("{head}汉字文本{}", tail);
    let original_len = original.len() as u64;
    let mut data = completed_tool("Bash", Some(original.clone()));
    data.bound_output_preview();
    let preview = data.output.as_deref().expect("bounded preview");
    assert!(original.len() > MAX_TOOL_OUTPUT_PREVIEW_BYTES);
    assert!(
        preview.len() <= MAX_TOOL_OUTPUT_PREVIEW_BYTES,
        "{}",
        preview.len()
    );
    assert!(preview.starts_with("HEAD-"));
    assert!(preview.ends_with("-TAIL"));
    assert!(preview.contains("\n... [truncated "), "{preview:?}");
    assert_eq!(data.truncated, Some(true));
    assert_eq!(data.original_bytes, Some(original_len));
    // The reported omitted count matches the bytes dropped from the original.
    let omitted_marker = preview
        .split("... [truncated ")
        .nth(1)
        .and_then(|rest| rest.split(" bytes]").next())
        .expect("omitted marker");
    let marker_at = preview.find("\n... [truncated ").unwrap();
    let tail_len = preview.len()
        - marker_at
        - "\n... [truncated ".len()
        - omitted_marker.len()
        - " bytes] ...\n".len();
    let omitted: u64 = omitted_marker.parse().unwrap();
    assert_eq!(
        omitted,
        original_len - (marker_at as u64) - (tail_len as u64)
    );

    let value = serde_json::to_value(&data).unwrap();
    assert_eq!(value["truncated"], true);
    assert_eq!(value["originalBytes"], original_len);
    assert_eq!(serde_json::from_value::<ToolCallData>(value).unwrap(), data);

    // Already bounded output is idempotent.
    let once = data.clone();
    data.bound_output_preview();
    assert_eq!(data, once);
}

#[test]
fn tool_output_preview_bounds_a_100kb_output() {
    let original = format!("HEAD{}TAIL", "x".repeat(100 * 1024));
    let mut data = ToolCallData {
        duration_ms: Some(12),
        is_error: Some(false),
        progress: Some("done".into()),
        input: Some(serde_json::json!({"command":"big"})),
        ..completed_tool("commandExecution", Some(original.clone()))
    };
    data.bound_output_preview();
    let output = data.output.as_deref().unwrap();
    assert!(output.len() <= MAX_TOOL_OUTPUT_PREVIEW_BYTES);
    assert!(output.starts_with("HEAD"));
    assert!(output.ends_with("TAIL"));
    assert_eq!(data.truncated, Some(true));
    assert_eq!(data.original_bytes, Some(original.len() as u64));
    let persisted =
        serde_json::to_string(&ActivityItem::new(0, ActivityData::ToolCall(data))).unwrap();
    assert!(
        persisted.len() <= 8 * 1024,
        "bounded item serializes to {} bytes",
        persisted.len()
    );
}

#[test]
fn reasoning_refit_treats_a_short_centered_marker_as_literal() {
    let side = "\u{1b}".repeat(2_000);
    let original = format!("{side}\n... [truncated 123 bytes] ...\n{side}");
    assert!(original.len() < MAX_REASONING_TEXT_BYTES);
    assert!(serde_json::to_string(&original).unwrap().len() > MAX_REASONING_TEXT_BYTES);
    let mut data = completed_reasoning(&original);
    data.bound_text();
    assert!(data.fit_text(512));
    let fitted = data.text.unwrap();
    let (_, _, size) = split_output_preview(&fitted, None).unwrap();
    assert_eq!(size, original.len() as u64);
}

#[test]
fn reasoning_refit_ignores_an_incidental_marker_in_the_retained_head() {
    let marker = "\n... [truncated 123 bytes] ...\n";
    let original = format!("HEAD{marker}{}TAIL", "\u{1b}".repeat(16_000));
    let mut data = completed_reasoning(&original);
    data.bound_text();
    assert!(data.fit_text(512));
    let fitted = data.text.unwrap();
    assert!(fitted.starts_with(&format!("HEAD{marker}")));
    let (head, tail, size) = split_output_preview(&fitted, None).unwrap();
    assert_eq!(size, original.len() as u64);
    assert!(original.starts_with(head) && original.ends_with(tail));
}

#[test]
fn reasoning_text_preview_is_utf8_safe_head_and_tail_bounded() {
    let mut small = completed_reasoning("short reasoning");
    small.bound_text();
    assert_eq!(small.text.as_deref(), Some("short reasoning"));

    for (label, original) in [
        (
            "ascii",
            format!("HEAD{}TAIL", "x".repeat(MAX_REASONING_TEXT_BYTES + 2048)),
        ),
        ("multibyte", format!("HEAD{}TAIL", "汉字🙂".repeat(2_000))),
    ] {
        let original_len = original.len() as u64;
        let mut data = completed_reasoning(original);
        data.bound_text();
        let preview = data.text.as_deref().expect("bounded reasoning text");
        assert!(
            preview.len() <= MAX_REASONING_TEXT_BYTES,
            "{label}: {} bytes",
            preview.len()
        );
        assert!(preview.starts_with("HEAD"), "{label}: {preview:?}");
        assert!(preview.ends_with("TAIL"), "{label}: {preview:?}");
        let marker_at = preview
            .find("\n... [truncated ")
            .unwrap_or_else(|| panic!("{label}: missing marker in {preview:?}"));
        let marker = "\n... [truncated ";
        let suffix = " bytes] ...\n";
        let after = &preview[marker_at + marker.len()..];
        let count_end = after
            .find(suffix)
            .unwrap_or_else(|| panic!("{label}: malformed marker in {preview:?}"));
        let omitted: u64 = after[..count_end].parse().expect("omitted byte count");
        let tail_start = marker_at + marker.len() + count_end + suffix.len();
        let retained = (marker_at + (preview.len() - tail_start)) as u64;
        assert_eq!(
            omitted,
            original_len - retained,
            "{label}: omitted bytes must match dropped source"
        );
        assert_eq!(
            preview.matches("\n... [truncated ").count(),
            1,
            "{label}: one marker only"
        );

        let once = data.clone();
        data.bound_text();
        assert_eq!(data, once, "{label}: bounding is idempotent");

        assert!(data.fit_text(256), "{label}: refit to a smaller budget");
        let fitted = data.text.as_deref().expect("fitted reasoning text");
        assert!(fitted.len() <= 256, "{label}: {}", fitted.len());
        assert!(fitted.starts_with("HEAD"), "{label}: {fitted:?}");
        assert!(fitted.ends_with("TAIL"), "{label}: {fitted:?}");
        assert_eq!(fitted.matches("\n... [truncated ").count(), 1);
        let once = data.clone();
        assert!(data.fit_text(256));
        assert_eq!(data, once);
    }
}

#[test]
fn plain_per_step_lifecycle_boundaries_are_distinguished_from_substantive_ones() {
    let lifecycle = |scope, phase, stop_reason: Option<&str>, aborted, will_retry| LifecycleData {
        scope,
        phase,
        stop_reason: stop_reason.map(str::to_owned),
        will_retry,
        aborted,
    };
    assert!(lifecycle(
        LifecycleScope::Turn,
        LifecyclePhase::Start,
        None,
        None,
        None
    )
    .is_plain_step_boundary());
    assert!(
        lifecycle(LifecycleScope::Turn, LifecyclePhase::End, None, None, None)
            .is_plain_step_boundary()
    );
    for reason in ["completed", "success", "stop", "end_turn"] {
        assert!(
            lifecycle(
                LifecycleScope::Turn,
                LifecyclePhase::End,
                Some(reason),
                None,
                None
            )
            .is_plain_step_boundary(),
            "{reason}"
        );
    }
    assert!(!lifecycle(
        LifecycleScope::Turn,
        LifecyclePhase::End,
        Some("failed"),
        None,
        None
    )
    .is_plain_step_boundary());
    assert!(!lifecycle(
        LifecycleScope::Turn,
        LifecyclePhase::End,
        Some("interrupted"),
        None,
        None
    )
    .is_plain_step_boundary());
    assert!(!lifecycle(
        LifecycleScope::Turn,
        LifecyclePhase::End,
        Some("completed"),
        Some(true),
        None
    )
    .is_plain_step_boundary());
    assert!(!lifecycle(
        LifecycleScope::Turn,
        LifecyclePhase::End,
        Some("completed"),
        None,
        Some(true)
    )
    .is_plain_step_boundary());
    for scope in [LifecycleScope::Session, LifecycleScope::Agent] {
        assert!(!lifecycle(scope, LifecyclePhase::Start, None, None, None).is_plain_step_boundary());
        assert!(!lifecycle(scope, LifecyclePhase::End, None, None, None).is_plain_step_boundary());
        assert!(
            !lifecycle(scope, LifecyclePhase::Settled, None, None, None).is_plain_step_boundary()
        );
    }
    assert!(!lifecycle(
        LifecycleScope::Turn,
        LifecyclePhase::Settled,
        None,
        None,
        None
    )
    .is_plain_step_boundary());
}

#[test]
fn fit_output_preview_reshrinks_an_existing_preview_without_double_marking() {
    let original = format!("HEAD{}TAIL", "\u{1b}".repeat(120_000));
    let original_len = original.len() as u64;
    let mut data = completed_tool("Bash", Some(original));
    data.bound_output_preview();
    let bounded = data.output.as_deref().expect("worker preview");
    assert_eq!(bounded.matches("[truncated ").count(), 1);
    assert_eq!(data.original_bytes, Some(original_len));

    let minimum = data.minimum_output_preview_budget().expect("output");
    let mut too_small = data.clone();
    assert!(!too_small.fit_output_preview(minimum - 1));
    assert_eq!(too_small, data);
    let mut exact = data.clone();
    assert!(exact.fit_output_preview(minimum));
    assert!(exact.output.as_ref().unwrap().len() <= minimum);
    assert_eq!(exact.original_bytes, Some(original_len));

    assert!(data.fit_output_preview(1024));
    let fitted = data.output.as_deref().expect("fitted preview");
    assert!(fitted.len() <= 1024, "{} bytes", fitted.len());
    assert!(fitted.starts_with("HEAD"));
    assert!(fitted.ends_with("TAIL"));
    assert_eq!(fitted.matches("[truncated ").count(), 1, "{fitted:?}");
    assert_eq!(data.truncated, Some(true));
    assert_eq!(data.original_bytes, Some(original_len));

    // Re-fitting at an equal budget is a no-op; an impossible budget leaves it untouched.
    let once = data.clone();
    assert!(data.fit_output_preview(1024));
    assert_eq!(data, once);
    assert!(!data.fit_output_preview(4));
    assert_eq!(data, once);

    let item = ActivityItem::new(0, ActivityData::ToolCall(data));
    let serialized = serde_json::to_string(&item).unwrap();
    assert!(
        serialized.len() <= crate::MAX_TOOL_CALL_PAYLOAD_BYTES,
        "serialized item is {} bytes",
        serialized.len()
    );
}

#[test]
fn activity_enum_wire_tokens_round_trip_and_reject_unknown() {
    for (status, token) in [
        (ActivityStatus::Running, "running"),
        (ActivityStatus::Completed, "completed"),
        (ActivityStatus::Incomplete, "incomplete"),
    ] {
        assert_eq!(
            serde_json::to_string(&status).unwrap(),
            format!("\"{token}\"")
        );
        assert_eq!(
            serde_json::from_str::<ActivityStatus>(&format!("\"{token}\"")).unwrap(),
            status
        );
    }
    assert!(serde_json::from_str::<ActivityStatus>("\"failed\"").is_err());

    for (scope, token) in [
        (LifecycleScope::Session, "session"),
        (LifecycleScope::Agent, "agent"),
        (LifecycleScope::Turn, "turn"),
    ] {
        assert_eq!(
            serde_json::to_string(&scope).unwrap(),
            format!("\"{token}\"")
        );
        assert_eq!(
            serde_json::from_str::<LifecycleScope>(&format!("\"{token}\"")).unwrap(),
            scope
        );
    }
    for (phase, token) in [
        (LifecyclePhase::Start, "start"),
        (LifecyclePhase::End, "end"),
        (LifecyclePhase::Settled, "settled"),
    ] {
        assert_eq!(
            serde_json::to_string(&phase).unwrap(),
            format!("\"{token}\"")
        );
        assert_eq!(
            serde_json::from_str::<LifecyclePhase>(&format!("\"{token}\"")).unwrap(),
            phase
        );
    }
    for (role, token) in [
        (MessageRole::Assistant, "assistant"),
        (MessageRole::User, "user"),
        (MessageRole::System, "system"),
    ] {
        assert_eq!(
            serde_json::to_string(&role).unwrap(),
            format!("\"{token}\"")
        );
        assert_eq!(
            serde_json::from_str::<MessageRole>(&format!("\"{token}\"")).unwrap(),
            role
        );
    }
    for (outcome, token) in [
        (RunEndOutcome::Completed, "completed"),
        (RunEndOutcome::Failed, "failed"),
        (RunEndOutcome::Interrupted, "interrupted"),
    ] {
        assert_eq!(outcome.as_str(), token);
        assert_eq!(RunEndOutcome::parse(token), Some(outcome));
        assert_eq!(
            serde_json::to_string(&outcome).unwrap(),
            format!("\"{token}\"")
        );
        assert_eq!(
            serde_json::from_str::<RunEndOutcome>(&format!("\"{token}\"")).unwrap(),
            outcome
        );
    }
    assert_eq!(RunEndOutcome::parse("cancelled"), None);
    assert!(serde_json::from_str::<RunEndOutcome>("\"cancelled\"").is_err());
}

#[test]
fn run_record_and_usage_serde_boundaries() {
    let minimal: RunRecord = serde_json::from_str(r#"{"executorKind":"claude"}"#).unwrap();
    assert_eq!(minimal.executor_kind, ExecutorKind::Claude);
    assert_eq!(minimal.model, None);
    assert_eq!(minimal.session_id, None);
    assert_eq!(minimal.started_at_ms, None);
    assert_eq!(minimal.ended_at_ms, None);
    assert_eq!(minimal.end_outcome, None);
    let value = serde_json::to_value(&minimal).unwrap();
    assert_eq!(value["executorKind"], "claude");
    assert_eq!(value["model"], serde_json::Value::Null);
    assert!(value.get("endOutcome").is_none());
    assert_eq!(serde_json::from_value::<RunRecord>(value).unwrap(), minimal);
    assert!(serde_json::from_str::<RunRecord>("{}").is_err());
    assert!(
        serde_json::from_str::<RunRecord>(r#"{"executorKind":"claude","extra":true}"#).is_err()
    );

    let usage = Usage {
        input_tokens: Some(u64::MAX),
        output_tokens: Some(0),
        cache_read_tokens: None,
        cache_write_tokens: Some(1),
        reasoning_tokens: None,
    };
    let value = serde_json::to_value(usage).unwrap();
    assert_eq!(value["inputTokens"], u64::MAX);
    assert_eq!(value["cacheReadTokens"], serde_json::Value::Null);
    assert_eq!(serde_json::from_value::<Usage>(value).unwrap(), usage);

    let mut total = usage;
    total.accumulate(&Usage {
        input_tokens: Some(1),
        ..Usage::default()
    });
    assert_eq!(total.input_tokens, Some(u64::MAX), "saturates on overflow");
    assert_eq!(total.output_tokens, Some(0), "an observed zero stays zero");
    assert_eq!(total.cache_read_tokens, None);
    assert_eq!(total.cache_write_tokens, Some(1));
    assert_eq!(total.reasoning_tokens, None);
}

#[test]
fn activity_item_optional_provenance_round_trips_and_omits_unknowns() {
    let mut item = ActivityItem::new(
        2,
        ActivityData::Output(OutputData {
            text: "all done".into(),
        }),
    );
    item.round_number = Some(3);
    item.source_type = Some("assistant".into());
    item.source_subtype = Some("text".into());
    item.source_id = Some("src-1".into());
    item.parent_seq = Some(1);
    item.timestamp_ms = Some(1_700_000_000_000);
    let value = serde_json::to_value(&item).unwrap();
    for key in [
        "roundNumber",
        "sourceType",
        "sourceSubtype",
        "sourceId",
        "parentSeq",
        "timestampMs",
    ] {
        assert!(value.get(key).is_some(), "missing {key}");
    }
    assert!(
        value.get("receivedAtMs").is_none(),
        "an unknown receipt time stays omitted"
    );
    assert_eq!(serde_json::from_value::<ActivityItem>(value).unwrap(), item);
}

#[test]
fn activity_item_validation_accepts_positive_or_absent_rounds_only() {
    let mut item = ActivityItem::new(0, ActivityData::Unknown(UnknownData { count: 0 }));
    assert!(item.validate_round_number().is_ok());
    assert!(!item.is_omitted());
    assert!(item.validate_received_at_ms().is_ok());
    item.round_number = Some(1);
    assert!(item.validate_round_number().is_ok());
    item.round_number = Some(0);
    assert_eq!(
        item.validate_round_number(),
        Err("activity roundNumber must be positive".to_owned())
    );
}

#[test]
fn malformed_activity_items_are_rejected() {
    for body in [
        serde_json::json!({ "seq": 0 }),
        serde_json::json!({ "seq": 0, "kind": "message" }),
        serde_json::json!({
            "kind": "message",
            "data": { "role": "assistant", "status": "completed", "text": "x" }
        }),
        serde_json::json!({ "seq": -1, "kind": "unknown", "data": { "count": 1 } }),
        serde_json::json!({ "seq": 1.5, "kind": "unknown", "data": { "count": 1 } }),
        serde_json::json!({ "seq": 0, "kind": "notAKind", "data": {} }),
        serde_json::json!({
            "seq": 0,
            "kind": "toolCall",
            "data": { "status": "completed" }
        }),
        serde_json::json!({
            "seq": 0,
            "kind": "error",
            "data": { "text": "x", "extra": 1 }
        }),
    ] {
        assert!(
            serde_json::from_value::<ActivityItem>(body.clone()).is_err(),
            "{body}"
        );
    }
    for data in [serde_json::Value::Null, serde_json::json!([])] {
        let body = serde_json::json!({ "seq": 0, "kind": "message", "data": data });
        assert!(serde_json::from_value::<ActivityItem>(body).is_err());
    }
}

#[test]
fn upload_request_and_activity_page_round_trip_with_defaults() {
    let request = ActivityUploadRequest {
        run: Some(RunRecord {
            executor_kind: ExecutorKind::Claude,
            model: Some("model-a".into()),
            session_id: None,
            started_at_ms: Some(10),
            ended_at_ms: Some(20),
            end_outcome: Some(RunEndOutcome::Completed),
        }),
        items: vec![ActivityItem::new(
            1,
            ActivityData::Output(OutputData {
                text: "done".into(),
            }),
        )],
    };
    let value = serde_json::to_value(&request).unwrap();
    assert_eq!(value["run"]["endOutcome"], "completed");
    assert_eq!(value["items"][0]["kind"], "output");
    assert_eq!(
        serde_json::from_value::<ActivityUploadRequest>(value).unwrap(),
        request
    );
    assert_eq!(
        serde_json::from_str::<ActivityUploadRequest>(r#"{"run":null}"#).unwrap(),
        ActivityUploadRequest::default()
    );
    assert!(serde_json::from_str::<ActivityUploadRequest>(r#"{"items":[null]}"#).is_err());

    let page: ActivityPage = serde_json::from_value(serde_json::json!({
        "taskId": "ABCDEFGHJKMNPQRS",
        "items": [],
        "truncated": false
    }))
    .unwrap();
    assert_eq!(page.next_seq, None);
    assert!(!page.truncated);
    let value = serde_json::to_value(&page).unwrap();
    assert_eq!(value["nextSeq"], serde_json::Value::Null);
    let receipt = ActivityUploadReceipt {
        task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        stored: 0,
        changed: false,
    };
    let value = serde_json::to_value(&receipt).unwrap();
    assert_eq!(
        serde_json::from_value::<ActivityUploadReceipt>(value).unwrap(),
        receipt
    );
}

#[test]
fn reasoning_preview_minimum_budget_and_infeasible_refit() {
    let mut absent = ReasoningData {
        text: None,
        ..completed_reasoning("")
    };
    assert_eq!(absent.minimum_text_budget(), None);
    assert!(absent.fit_text(0));
    assert_eq!(absent.text, None);

    let short = completed_reasoning("short");
    assert_eq!(
        short.minimum_text_budget(),
        Some("\n... [truncated 5 bytes] ...\n".len())
    );
    let original = format!("HEAD{}TAIL", "x".repeat(MAX_REASONING_TEXT_BYTES + 100));
    let mut data = completed_reasoning(original);
    data.bound_text();
    let minimum = data.minimum_text_budget().expect("minimum budget");
    let before = data.clone();
    assert!(!data.fit_text(minimum - 1));
    assert_eq!(
        data, before,
        "an infeasible budget leaves the text untouched"
    );
    assert!(data.fit_text(minimum));
    let fitted = data.text.as_deref().unwrap();
    assert!(fitted.len() <= minimum);
    assert_eq!(fitted.matches("[truncated ").count(), 1);

    let mut no_output = completed_tool("Bash", None);
    assert_eq!(no_output.minimum_output_preview_budget(), None);
    assert!(no_output.fit_output_preview(0));
    assert_eq!(no_output.output, None);
}

#[test]
fn malformed_preview_markers_are_treated_as_literal_content() {
    let malformed = "\n... [truncated 12x bytes] ...\n";
    let overflow = "\n... [truncated 99999999999999999999999999 bytes] ...\n";
    let original = format!(
        "HEAD{malformed}{overflow}{}TAIL",
        "y".repeat(MAX_REASONING_TEXT_BYTES + 512)
    );
    let original_len = original.len() as u64;
    let mut data = completed_reasoning(&original);
    data.bound_text();
    assert!(data.fit_text(1024));
    let fitted = data.text.as_deref().unwrap();
    assert!(fitted.len() <= 1024);
    let (head, tail, size) = split_output_preview(fitted, None).expect("real preview marker");
    assert_eq!(size, original_len);
    assert!(original.starts_with(head));
    assert!(original.ends_with(tail));
}

#[test]
fn plain_step_stop_reason_is_case_and_whitespace_insensitive() {
    for reason in [" completed ", "END_TURN", "Stop", "\tSuccess\n"] {
        assert!(is_plain_step_stop_reason(reason), "{reason:?}");
    }
    for reason in ["", "stopped", "cancelled", "error"] {
        assert!(!is_plain_step_stop_reason(reason), "{reason:?}");
    }
}
