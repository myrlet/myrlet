//! Wire boundaries shared by HTTP, stdio MCP and Remote MCP.

use protocol::{
    cancelled_request_key, initialize_result, mcp_notification_frame, mcp_tool_mode, mcp_tools,
    message_id, parse_arguments, parse_mentions, parse_request_id, parse_space, request_key,
    validate_doc_id, AppendTaskArgs, ChatListArgs, CloseTaskArgs, CompletionPolicy,
    CreateSpaceMessageRequest, DependencyCondition, HubStreamEvent, ListTasksArgs, McpMode,
    MentionTarget, RelatedTaskSummary, ReportProgressArgs, ReportResultArgs, SettleTaskArgs,
    SpaceMessageCursor, SpaceMessagePage, SpaceMessageValidationError, SubmitTaskArgs,
    TaskControlRequest, TaskDefinition, TaskRecord, TaskStatus, TaskValidationError,
    WatchAttentionArgs, MAX_CONTROL_MESSAGE_BYTES, MAX_INBOX_MARKDOWN_BYTES, MAX_PROMPT_BYTES,
    MAX_SPACE_MESSAGE_LIMIT, MAX_TAGS, MAX_TAG_CHARS, MAX_TITLE_CHARS, MCP_LATEST_PROTOCOL_VERSION,
};
use serde_json::{json, Value};

const ID: &str = "ABCDEFGHJKMNPQRS";

#[test]
fn definition_round_trips_defaults_and_rejects_unknown_nested_fields() {
    let raw = json!({"title":"contract", "prompt":"verify", "dependencies":[{"taskId":ID}],
        "execution":{"parameters":{"opaque":[true, null, {}]}}});
    let task: TaskDefinition = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(task.space_id.as_str(), "general");
    assert_eq!(task.execution.completion_policy, CompletionPolicy::Auto);
    assert_eq!(
        task.dependencies[0].condition,
        DependencyCondition::Finished
    );
    let encoded = serde_json::to_value(&task).unwrap();
    assert_eq!(encoded["dependencies"][0]["condition"], "finished");
    assert_eq!(
        encoded["execution"]["parameters"],
        raw["execution"]["parameters"]
    );
    assert_eq!(
        serde_json::from_value::<TaskDefinition>(encoded).unwrap(),
        task
    );
    for pointer in ["", "/dependencies/0", "/execution", "/routing"] {
        let mut bad = serde_json::to_value(&task).unwrap();
        bad.pointer_mut(pointer).unwrap()["extra"] = json!(0);
        assert!(
            serde_json::from_value::<TaskDefinition>(bad).is_err(),
            "{pointer}"
        );
    }
}

#[test]
fn mcp_role_submission_distinguishes_absent_from_explicit_defaults() {
    for explicit in [false, true] {
        let mut raw = json!({"title":"review", "role":"reviewer", "depends_on_idle":[ID]});
        if explicit {
            raw["capabilities"] = json!([]);
            raw["priority"] = json!("normal");
            raw["completion_policy"] = json!("auto");
        }
        let (task, key) = parse_arguments::<SubmitTaskArgs>(raw)
            .unwrap()
            .into_definition()
            .unwrap();
        assert!(key.is_none());
        assert_eq!(task.validate_draft(), Ok(()));
        assert_eq!(task.validate(), Err(TaskValidationError::EmptyPrompt));
        let wire = task.submission_json();
        assert!(wire.get("spaceId").is_none());
        assert_eq!(
            wire["dependencies"],
            json!([{"taskId":ID, "condition":"idle"}])
        );
        if explicit {
            assert_eq!(wire["routing"], json!({"requiredCapabilities":[]}));
            assert_eq!(wire["execution"], json!({"completionPolicy":"auto"}));
            assert_eq!(wire["priority"], "normal");
        } else {
            for name in ["routing", "execution", "priority"] {
                assert!(wire.get(name).is_none());
            }
        }
        let decoded: TaskDefinition = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(decoded.submission_json(), wire);
    }
}

#[test]
fn task_limits_count_unicode_scalars_for_labels_and_bytes_for_prompts() {
    let mut task: TaskDefinition = serde_json::from_value(json!({
        "title":"🙂".repeat(MAX_TITLE_CHARS), "prompt":"é".repeat(MAX_PROMPT_BYTES / 2),
        "tags":vec!["界".repeat(MAX_TAG_CHARS); MAX_TAGS], "dependencies":[]
    }))
    .unwrap();
    assert_eq!(task.validate(), Ok(()));
    task.title.push('🙂');
    assert_eq!(
        task.validate_draft(),
        Err(TaskValidationError::TitleTooLong)
    );
    task.title.pop();
    task.prompt.push('x');
    assert_eq!(
        task.validate_schedule(),
        Err(TaskValidationError::PromptTooLong)
    );
    task.prompt.pop();
    task.tags[0].push('x');
    assert_eq!(task.validate(), Err(TaskValidationError::TagTooLong));
    task.tags.push(String::new());
    assert_eq!(task.validate(), Err(TaskValidationError::TooManyTags));
}

#[test]
fn task_read_projections_accept_additive_fields_but_hide_content_in_debug() {
    let summary: RelatedTaskSummary = serde_json::from_value(json!({
        "id": ID, "depth":0, "title":"private-title", "status":"queued", "future":123
    }))
    .unwrap();
    assert!(summary.dependencies.is_empty() && summary.blocked_by.is_empty());
    let wire = serde_json::to_value(&summary).unwrap();
    assert!(wire.get("future").is_none());
    assert_eq!(
        serde_json::from_value::<RelatedTaskSummary>(wire).unwrap(),
        summary
    );
    let record: TaskRecord = serde_json::from_value(json!({
        "id":ID, "rootTaskId":ID, "depth":0, "status":"failed", "createdAtMs":0,
        "updatedAtMs":i64::MAX, "future":true, "failureDiagnostic":"private-stderr",
        "task":{"title":"t", "prompt":"private-prompt", "input":"private-input",
                "metadata":{"private-meta":1},"execution":{"parameters":{"private-param":true}}},
        "deliverable":{"result":{"markdown":"private-result", "sha256":"digest", "recordedAtMs":1}},
        "subtree":protocol::SubtreeCounts::default()
    }))
    .unwrap();
    assert!(!record.worker_online && !record.control_available && record.blocked_by.is_empty());
    assert_eq!(
        serde_json::to_value(&record).unwrap()["task"]["prompt"],
        "private-prompt"
    );
    let debug = format!(
        "{summary:?} {record:#?} {:?} {:?}",
        record.task, record.task.execution
    );
    assert!(!debug.contains("private-"));
}

#[test]
fn chat_request_is_closed_but_pages_allow_additions_and_omit_optional_fields() {
    let mut raw = json!({"markdown":"private-message"});
    let request: CreateSpaceMessageRequest = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(request.validate(), Ok(()));
    assert_eq!(serde_json::to_value(&request).unwrap(), raw);
    raw["senderKind"] = json!("admin");
    assert!(serde_json::from_value::<CreateSpaceMessageRequest>(raw).is_err());
    let mut wire = json!({"messages":[{"id":"msg_00000000000000000000000000000000", "spaceId":"general",
        "senderKind":"admin", "markdown":"private-body", "createdAtMs":0,"mentions":[],
        "deliveries":[{"target":"owner", "outcome":"attention", "requestId":"private-id"}],
        "inInbox":false,"visibility":"space"}], "nextCursor":"private-cursor"});
    let expected = wire.clone();
    wire["messages"][0]["future"] = json!(true);
    let page: SpaceMessagePage = serde_json::from_value(wire).unwrap();
    assert_eq!(serde_json::to_value(&page).unwrap(), expected);
    let message = &page.messages[0];
    assert!(
        !format!("{request:?} {page:?} {message:?} {:?}", message.deliveries).contains("private-")
    );
}

#[test]
fn mention_overflow_preserves_grammar_error_precedence_and_utf8_boundaries() {
    use SpaceMessageValidationError::*;
    let many = "@a @b @c @d @e @f ";
    assert_eq!(parse_mentions(many), Err(TooManyMentions));
    for (suffix, error) in [
        ("@all", BroadcastNotAllowed),
        ("@task:💥", InvalidTaskMention),
        ("@role:", InvalidRoleMention),
    ] {
        assert_eq!(parse_mentions(&format!("{many}{suffix}")), Err(error));
    }
    assert_eq!(
        parse_mentions("界@owner @owner @owner `@all` 多字节\\@admin").unwrap(),
        vec![MentionTarget::Owner]
    );
    let mut msg: CreateSpaceMessageRequest =
        serde_json::from_value(json!({"markdown":"é".repeat(MAX_INBOX_MARKDOWN_BYTES/2)})).unwrap();
    assert_eq!(msg.validate(), Ok(()));
    msg.markdown.push('!');
    assert_eq!(msg.validate(), Err(MarkdownTooLong));
}

#[test]
fn chat_cursor_and_limits_preserve_numeric_boundaries() {
    let id = "msg_00000000000000000000000000000000";
    for time in [i64::MIN, 0, i64::MAX] {
        let cursor = SpaceMessageCursor {
            created_at_ms: time,
            id: id.into(),
        };
        let args: ChatListArgs = parse_arguments(
            json!({"space_id":"general", "before":cursor.encode(),"limit":MAX_SPACE_MESSAGE_LIMIT}),
        )
        .unwrap();
        assert_eq!(args.into_parts().unwrap().2, Some(cursor));
    }
    for bad in [
        format!("9223372036854775808:{id}"),
        format!("1:{id}:x"),
        "x".repeat(65536),
    ] {
        assert!(SpaceMessageCursor::decode(&bad).is_none());
    }
    for limit in [0, MAX_SPACE_MESSAGE_LIMIT + 1] {
        assert!(
            parse_arguments::<ChatListArgs>(json!({"space_id":"general", "limit":limit}))
                .unwrap()
                .into_parts()
                .is_err()
        );
    }
}

#[test]
fn json_rpc_ids_and_cancellation_preserve_number_and_string_domains() {
    let mut obj = serde_json::Map::new();
    assert_eq!(message_id(&obj), Ok(None));
    for (id, key) in [
        (json!(i64::MIN), format!("n:{}", i64::MIN)),
        (json!(u64::MAX), format!("n:{}", u64::MAX)),
        (json!("1"), "s:1".into()),
        (json!(1), "n:1".into()),
    ] {
        obj.insert("id".into(), id.clone());
        assert_eq!(message_id(&obj), Ok(Some(id.clone())));
        assert_eq!(
            cancelled_request_key(Some(&json!({"requestId":id}))),
            Some(key)
        );
    }
    for bad in [Value::Null, json!(true), json!(1.5), json!([]), json!({})] {
        obj.insert("id".into(), bad.clone());
        assert!(message_id(&obj).is_err());
        assert!(request_key(&bad).is_none());
    }
}

#[test]
fn control_conversion_obeys_http_bounds_and_mcp_id_errors() {
    for id in [
        String::new(),
        "a".repeat(65),
        "a/b".into(),
        "bad\0id".into(),
        "é".into(),
    ] {
        let expected = parse_request_id(Some(id.clone())).unwrap_err();
        let raw = json!({"task_id":ID, "request_id":id});
        let close: CloseTaskArgs = parse_arguments(raw.clone()).unwrap();
        assert_eq!(close.into_request().unwrap_err(), expected);
        let mut raw = raw;
        raw["message"] = json!(" ");
        assert_eq!(
            parse_arguments::<AppendTaskArgs>(raw)
                .unwrap()
                .into_request()
                .unwrap_err(),
            expected
        );
    }
    for (message, round) in [
        ("a".repeat(MAX_CONTROL_MESSAGE_BYTES), u32::MAX),
        ("a".repeat(MAX_CONTROL_MESSAGE_BYTES + 1), 1),
        ("\t".into(), 1),
        ("x".into(), 0),
    ] {
        let id = "x".repeat(64);
        let args: AppendTaskArgs = parse_arguments(
            json!({"task_id":ID,"request_id":id,"message":message,"after_round":round}),
        )
        .unwrap();
        let http = TaskControlRequest::Append {
            request_id: id,
            message,
            after_round: Some(round),
        };
        assert_eq!(
            args.into_request().map(|(_, r)| r),
            http.validate().map(|_| http).map_err(|e| e.to_string())
        );
    }
}

#[test]
fn worker_aliases_decode_without_accepting_duplicates_or_unknown_keys() {
    let mut raw = json!({"task_id":ID, "roundNumber":u32::MAX, "steps":[]});
    let progress: ReportProgressArgs = parse_arguments(raw.clone()).unwrap();
    assert_eq!(progress.round_number, Some(u32::MAX));
    assert!(progress.progress.is_empty());
    raw["progress"] = json!([]);
    assert!(parse_arguments::<ReportProgressArgs>(raw).is_err());
    for name in ["text", "result", "result_text"] {
        let result: ReportResultArgs =
            parse_arguments(json!({"task_id":ID,(name):"text"})).unwrap();
        assert_eq!(result.text.as_deref(), Some("text"));
        assert!(!result.clear);
    }
    let mut raw = json!({"task_id":ID,"status":"idle"});
    assert_eq!(
        parse_arguments::<SettleTaskArgs>(raw.clone())
            .unwrap()
            .outcome,
        "idle"
    );
    raw["future"] = json!(false);
    assert!(parse_arguments::<SettleTaskArgs>(raw).is_err());
}

#[test]
fn mcp_invalid_keys_values_and_identifiers_never_echo_input() {
    let marker = "private-marker/".repeat(4096);
    for error in [
        parse_space(&marker).unwrap_err(),
        validate_doc_id(&marker).unwrap_err(),
        parse_arguments::<ListTasksArgs>(json!({"status":marker}))
            .err()
            .unwrap(),
        parse_arguments::<SubmitTaskArgs>(json!({"title":"ok", (marker.clone()):1}))
            .err()
            .unwrap(),
    ] {
        assert!(!error.contains("private-marker") && error.len() < 200);
    }
    let list: ListTasksArgs = parse_arguments(json!({"status":"idle"})).unwrap();
    assert_eq!(
        list.into_query(None).unwrap().status,
        Some(TaskStatus::Idle)
    );
}

#[test]
fn catalog_matches_modes_and_watch_bounds_and_negotiation_is_stable() {
    assert_eq!(mcp_tool_mode("myrlet_future_tool"), None);
    for mode in [McpMode::ReadOnly, McpMode::LightActions, McpMode::Full] {
        let wire = serde_json::to_value(mode).unwrap();
        assert_eq!(wire, mode.as_str());
        assert_eq!(serde_json::from_value::<McpMode>(wire).unwrap(), mode);
    }
    let watch = mcp_tools()
        .iter()
        .find(|v| v["name"] == "myrlet_watch_attention")
        .unwrap();
    let schema = &watch["inputSchema"]["properties"]["timeout_seconds"];
    let continuation = &watch["inputSchema"]["properties"]["continuation"];
    assert_eq!(continuation["type"], "string");
    let args = |v| {
        parse_arguments::<WatchAttentionArgs>(v)
            .unwrap()
            .into_parts()
    };
    assert_eq!(
        args(json!({})).unwrap().1,
        schema["default"].as_u64().unwrap()
    );
    for n in [0, 1, 86400, 86401, u64::MAX] {
        let bounds = schema["minimum"].as_u64().unwrap()..=schema["maximum"].as_u64().unwrap();
        assert_eq!(
            args(json!({"timeout_seconds":n})).is_ok(),
            bounds.contains(&n)
        );
    }
    assert_eq!(args(json!({})).unwrap().2, None);
    assert_eq!(
        args(json!({"continuation":"watch1:opaque"}))
            .unwrap()
            .2
            .as_deref(),
        Some("watch1:opaque")
    );
    assert!(parse_arguments::<WatchAttentionArgs>(json!({"continuation": 1})).is_err());
    let decision = protocol::WatchDecision::timeout(Vec::new())
        .with_continuation(Some("watch1:opaque".to_owned()));
    assert_eq!(
        serde_json::to_value(&decision).unwrap()["continuation"],
        "watch1:opaque"
    );
    assert!(
        serde_json::to_value(protocol::WatchDecision::timeout(Vec::new()))
            .unwrap()
            .get("continuation")
            .is_none()
    );
    let latest = initialize_result(
        "test",
        "instructions",
        Some(&json!({"protocolVersion":"future"})),
    )
    .unwrap();
    assert_eq!(latest["protocolVersion"], MCP_LATEST_PROTOCOL_VERSION);
    assert_eq!(
        initialize_result("test", "instructions", Some(&json!("bad")))
            .unwrap_err()
            .0,
        -32602
    );
}

#[test]
fn notifications_require_complete_matching_occurrences_and_keep_gap_explicit() {
    let mut event = HubStreamEvent {
        kind: "task.failed".into(),
        created_at_ms: 0,
        event_seq: u64::MAX,
        epoch_id: "epoch".into(),
        payload: json!({"name":"task.failed","eventId":"id","timestamp":"2026-01-01T00:00:00Z","data":{}}),
    };
    let frame = mcp_notification_frame(&event, false).unwrap();
    assert_eq!(
        frame,
        json!({"jsonrpc":"2.0","method":"notifications/message","params":{"level":"info","logger":"myrlet","data":event.payload}})
    );
    assert_eq!(
        mcp_notification_frame(&event, true).unwrap()["params"]["data"]["resyncRequired"],
        true
    );
    for payload in [
        json!({}),
        json!({"name":"task.failed","eventId":"a","timestamp":"b","data":[]}),
        json!({"name":"task.finished","eventId":"a","timestamp":"b","data":{}}),
    ] {
        event.payload = payload;
        assert!(mcp_notification_frame(&event, true).is_none());
    }
}
