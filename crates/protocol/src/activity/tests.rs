use super::*;

fn tool_facts(status: ActivityStatus) -> ToolFacts {
    ToolFacts {
        status,
        duration_ms: None,
        is_error: None,
        progress: None,
    }
}

#[test]
fn all_eleven_kinds_use_the_closed_camel_case_vocabulary() {
    let expected = [
        (ActivityKind::Lifecycle, "lifecycle"),
        (ActivityKind::Message, "message"),
        (ActivityKind::Reasoning, "reasoning"),
        (ActivityKind::Command, "command"),
        (ActivityKind::FileRead, "fileRead"),
        (ActivityKind::FileChange, "fileChange"),
        (ActivityKind::ToolCall, "toolCall"),
        (ActivityKind::BackgroundTask, "backgroundTask"),
        (ActivityKind::Notification, "notification"),
        (ActivityKind::Error, "error"),
        (ActivityKind::Unknown, "unknown"),
    ];
    for (kind, name) in expected {
        assert_eq!(serde_json::to_value(kind).unwrap(), name);
        assert_eq!(ActivityKind::parse(name), Some(kind));
    }
    for dead in ["prompt", "tool_call", "result", "thinking", "fileWrite"] {
        assert!(serde_json::from_value::<ActivityKind>(serde_json::json!(dead)).is_err());
    }
    assert_eq!(
        serde_json::to_value(ActivityStatus::Incomplete).unwrap(),
        "incomplete"
    );
}

#[test]
fn message_and_file_change_round_trip_with_the_kind_selected_payload() {
    let mut message = ActivityItem::new(
        0,
        ActivityKind::Message,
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

    let change = ActivityItem::new(
        1,
        ActivityKind::FileChange,
        ActivityData::FileChange(FileChangeData {
            status: ActivityStatus::Completed,
            duration_ms: Some(12),
            is_error: None,
            progress: None,
            files: vec![
                FileChange {
                    path: "src/config.rs".into(),
                    action: FileAction::Modify,
                    old_path: None,
                    added_lines: Some(12),
                    deleted_lines: Some(3),
                },
                FileChange {
                    path: "src/main.rs".into(),
                    action: FileAction::Modify,
                    old_path: None,
                    added_lines: None,
                    deleted_lines: None,
                },
            ],
        }),
    );
    let value = serde_json::to_value(&change).unwrap();
    assert_eq!(value["kind"], "fileChange");
    assert_eq!(value["data"]["files"][0]["addedLines"], 12);
    assert!(value["data"]["files"][1].get("addedLines").is_none());
    assert_eq!(
        serde_json::from_value::<ActivityItem>(value).unwrap(),
        change
    );
}

#[test]
fn reasoning_text_and_provider_summary_are_independent_optional_fields() {
    let item = ActivityItem::new(
        0,
        ActivityKind::Reasoning,
        ActivityData::Reasoning(ReasoningData {
            status: ActivityStatus::Completed,
            text: Some("emitted thinking body".into()),
            display_summary: Some("provider summary".into()),
            duration_ms: None,
            estimated_tokens: None,
        }),
    );
    let value = serde_json::to_value(&item).unwrap();
    assert_eq!(value["data"]["text"], "emitted thinking body");
    assert_eq!(value["data"]["displaySummary"], "provider summary");
    assert_eq!(serde_json::from_value::<ActivityItem>(value).unwrap(), item);

    let text_only = ActivityItem::new(
        1,
        ActivityKind::Reasoning,
        ActivityData::Reasoning(ReasoningData {
            status: ActivityStatus::Completed,
            text: Some("text only".into()),
            display_summary: None,
            duration_ms: None,
            estimated_tokens: None,
        }),
    );
    let value = serde_json::to_value(&text_only).unwrap();
    assert_eq!(value["data"]["text"], "text only");
    assert!(value["data"].get("displaySummary").is_none());
}

#[test]
fn zero_and_unknown_line_counts_stay_distinguishable() {
    let file = |added| FileChange {
        path: "a".into(),
        action: FileAction::Create,
        old_path: None,
        added_lines: added,
        deleted_lines: Some(0),
    };
    let zero = serde_json::to_value(file(Some(0))).unwrap();
    let unknown = serde_json::to_value(file(None)).unwrap();
    assert_eq!(zero["addedLines"], 0);
    assert!(unknown.get("addedLines").is_none());
}

#[test]
fn unknown_requires_a_source_type_and_keeps_its_count() {
    let raw = serde_json::json!({
        "seq": 3,
        "kind": "unknown",
        "data": { "count": 2 },
    });
    assert!(serde_json::from_value::<ActivityItem>(raw).is_err());
    let with_source = serde_json::json!({
        "seq": 3,
        "kind": "unknown",
        "sourceType": "new_event",
        "data": { "count": 2 },
    });
    let item: ActivityItem = serde_json::from_value(with_source).unwrap();
    assert_eq!(item.kind, ActivityKind::Unknown);
    assert_eq!(item.source_type.as_deref(), Some("new_event"));
    assert_eq!(item.data, ActivityData::Unknown(UnknownData { count: 2 }));
}

#[test]
fn an_oversized_item_placeholder_replaces_data_for_any_kind() {
    let item = ActivityItem::omitted(7, ActivityKind::Command, 3_000_000);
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
            ActivityKind::Lifecycle,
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
            ActivityKind::Reasoning,
            ActivityData::Reasoning(ReasoningData {
                status: ActivityStatus::Completed,
                text: Some("reasoning body".into()),
                display_summary: Some("thought".into()),
                duration_ms: Some(5),
                estimated_tokens: None,
            }),
        ),
        ActivityItem::new(
            2,
            ActivityKind::Command,
            ActivityData::Command(CommandData {
                status: ActivityStatus::Completed,
                duration_ms: None,
                is_error: Some(false),
                progress: None,
                command: "ls".into(),
                stdout: None,
                stderr: None,
                output: Some("a".into()),
                exit_code: Some(0),
            }),
        ),
        ActivityItem::new(
            3,
            ActivityKind::FileRead,
            ActivityData::FileRead(FileReadData {
                status: ActivityStatus::Running,
                duration_ms: None,
                is_error: None,
                progress: None,
                path: Some("a".into()),
                start_line: Some(10),
                line_limit: Some(20),
            }),
        ),
        ActivityItem::new(
            4,
            ActivityKind::ToolCall,
            ActivityData::ToolCall(ToolCallData {
                status: ActivityStatus::Completed,
                duration_ms: None,
                is_error: None,
                progress: None,
                name: "WebFetch".into(),
                input: Some(serde_json::json!({"url":"https://example.com"})),
                output: Some("ok".into()),
            }),
        ),
        ActivityItem::new(
            5,
            ActivityKind::BackgroundTask,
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
            ActivityKind::Notification,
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
            ActivityKind::Error,
            ActivityData::Error(ErrorData {
                text: "boom".into(),
                code: Some("E1".into()),
            }),
        ),
        ActivityItem::new(
            8,
            ActivityKind::Unknown,
            ActivityData::Unknown(UnknownData { count: 1 }),
        ),
    ];
    // `unknown` always carries the native source type it could not project.
    let mut cases = cases;
    cases[8].source_type = Some("new_event".into());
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
    assert_eq!(
        tool_facts(ActivityStatus::Running).status,
        ActivityStatus::Running
    );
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
fn run_record_and_usage_round_trip_with_nullable_tokens() {
    let run = RunRecord {
        executor_kind: ExecutorKind::Codex,
        model: None,
        session_id: Some("thread_1".into()),
        started_at_ms: Some(1_764_070_000_000),
        ended_at_ms: Some(1_764_070_060_000),
        end_outcome: Some(crate::RunEndOutcome::Failed),
        usage: Some(Usage {
            input_tokens: Some(1200),
            output_tokens: Some(340),
            cache_read_tokens: Some(0),
            cache_write_tokens: None,
            reasoning_tokens: Some(90),
        }),
    };
    let value = serde_json::to_value(run.clone()).unwrap();
    assert_eq!(value["executorKind"], "codex");
    assert!(value["model"].is_null());
    assert_eq!(value["endOutcome"], "failed");
    assert_eq!(value["usage"]["inputTokens"], 1200);
    assert!(value["usage"]["cacheWriteTokens"].is_null());
    assert!(value["usage"]["reasoningTokens"].is_number());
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
    let upload: ActivityUploadRequest = serde_json::from_str(r#"{"summary":"done"}"#).unwrap();
    assert!(upload.items.is_empty());
    assert!(upload.run.is_none());
    assert_eq!(upload.summary.as_deref(), Some("done"));
    assert!(serde_json::from_str::<ActivityUploadRequest>(r#"{"unknownField":"d"}"#).is_err());
}

#[test]
fn activity_page_and_receipt_serialize_camel_case() {
    let page = ActivityPage {
        task_id: TaskId::new("task_1"),
        items: vec![ActivityItem::new(
            0,
            ActivityKind::Message,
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
    assert_eq!(value["taskId"], "task_1");
    assert_eq!(value["nextSeq"], 1);
    assert_eq!(value["truncated"], true);
    let receipt = ActivityUploadReceipt {
        task_id: TaskId::new("task_1"),
        stored: 3,
        changed: true,
    };
    assert_eq!(
        serde_json::to_value(receipt).unwrap(),
        serde_json::json!({ "taskId": "task_1", "stored": 3, "changed": true })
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
