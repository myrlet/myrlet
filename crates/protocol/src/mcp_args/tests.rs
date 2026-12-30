use super::*;
use crate::{InboxChoice, InboxDecision, TaskCursor, TaskId, MAX_TASK_LIST_LIMIT};

#[test]
fn parse_arguments_reports_safe_error_classes_without_echoing_input() {
    let marker = "private-input-marker/".repeat(32);
    assert_eq!(
        parse_arguments::<ShowTaskArgs>(serde_json::json!({}))
            .err()
            .expect("missing field"),
        "invalid arguments: missing field"
    );
    let unknown = parse_arguments::<ShowTaskArgs>(serde_json::json!({
        (marker.clone()): true
    }))
    .err()
    .expect("unknown field");
    assert_eq!(unknown, "invalid arguments: unknown field");
    let invalid = parse_arguments::<ShowTaskArgs>(serde_json::json!({"task_id": marker.clone()}))
        .err()
        .expect("invalid value");
    assert_eq!(invalid, "invalid arguments: invalid value");
    for error in [unknown, invalid] {
        assert!(!error.contains("private-input-marker"), "{error}");
        assert!(error.len() < 200, "{error}");
    }
}

#[test]
fn json_rpc_helpers_validate_tool_call_shapes_and_preserve_result_shapes() {
    let (name, arguments) =
        tool_call_parameters(Some(&serde_json::json!({"name": "myrlet_stats"}))).unwrap();
    assert_eq!(name, "myrlet_stats");
    assert_eq!(arguments, None);
    let (_, arguments) = tool_call_parameters(Some(
        &serde_json::json!({"name": "myrlet_stats", "arguments": {"limit": 1}}),
    ))
    .unwrap();
    assert_eq!(arguments, Some(serde_json::json!({"limit": 1})));
    let (_, arguments) = tool_call_parameters(Some(
        &serde_json::json!({"name": "myrlet_stats", "arguments": null}),
    ))
    .unwrap();
    assert_eq!(arguments, None);

    for (params, message) in [
        (None, "tools/call params must be an object"),
        (
            Some(serde_json::json!([])),
            "tools/call params must be an object",
        ),
        (
            Some(serde_json::json!({"arguments": {}})),
            "tools/call requires a string name",
        ),
        (
            Some(serde_json::json!({"name": 1})),
            "tools/call requires a string name",
        ),
        (
            Some(serde_json::json!({"name": "myrlet_stats", "arguments": []})),
            "tools/call arguments must be a JSON object",
        ),
    ] {
        assert_eq!(
            tool_call_parameters(params.as_ref()),
            Err((-32602, message.to_owned()))
        );
    }

    assert_eq!(
        tool_result("{}".to_owned(), false),
        serde_json::json!({"content": [{"type": "text", "text": "{}"}]})
    );
    assert_eq!(
        tool_result("failed".to_owned(), true),
        serde_json::json!({
            "content": [{"type": "text", "text": "failed"}],
            "isError": true
        })
    );
    assert_eq!(
        error_response(serde_json::json!("req"), -32602, "invalid params"),
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": "req",
            "error": {"code": -32602, "message": "invalid params"}
        })
    );
    assert_eq!(
        error_response_with_data(
            serde_json::json!(7),
            -32001,
            "limited",
            serde_json::json!({})
        ),
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 7,
            "error": {"code": -32001, "message": "limited", "data": {}}
        })
    );
}

#[test]
fn cursor_and_resource_converters_reject_malformed_values_without_echo() {
    let marker = "private-cursor-marker/".repeat(32);
    let chat: ChatListArgs = parse_arguments(serde_json::json!({
        "space_id": "general",
        "before": marker,
    }))
    .unwrap();
    let inbox: ListMessagesArgs = parse_arguments(serde_json::json!({"cursor": marker})).unwrap();
    let brief: OwnerBriefArgs =
        parse_arguments(serde_json::json!({"inbox_cursor": marker})).unwrap();
    let archived: ListTasksArgs = parse_arguments(serde_json::json!({"archived": marker})).unwrap();
    let space: ListTasksArgs = parse_arguments(serde_json::json!({"space_id": marker})).unwrap();

    for error in [
        chat.into_parts().unwrap_err(),
        inbox.into_parts().unwrap_err(),
        brief.into_cursor().unwrap_err(),
        archived.into_query(None).unwrap_err(),
        space.into_query(None).unwrap_err(),
    ] {
        assert!(!error.contains("private-cursor-marker"), "{error}");
        assert!(error.len() < 200, "{error}");
    }
    let chat: ChatListArgs = parse_arguments(serde_json::json!({
        "space_id": "general",
        "before": "private-cursor-marker/private-cursor-marker",
    }))
    .unwrap();
    assert_eq!(
        chat.into_parts().unwrap_err(),
        "before is not a Space Chat cursor this Hub issued"
    );
    let inbox: ListMessagesArgs = parse_arguments(serde_json::json!({
        "cursor": "private-cursor-marker/private-cursor-marker",
    }))
    .unwrap();
    assert_eq!(
        inbox.into_parts().unwrap_err(),
        "cursor is not a cursor this Hub issued"
    );
    let brief: OwnerBriefArgs = parse_arguments(serde_json::json!({
        "inbox_cursor": "private-cursor-marker/private-cursor-marker",
    }))
    .unwrap();
    assert_eq!(
        brief.into_cursor().unwrap_err(),
        "inbox_cursor must be a valid Inbox cursor returned by a previous owner brief"
    );
}

#[test]
fn chat_document_and_worker_converters_enforce_required_shapes() {
    let chat: ChatPostArgs = parse_arguments(serde_json::json!({
        "space_id": "general",
        "message": "m",
        "intent": "announcement",
    }))
    .unwrap();
    assert_eq!(
        chat.into_request().unwrap_err(),
        "intent must be notice or decision"
    );
    let chat: ChatPostArgs = parse_arguments(serde_json::json!({
        "space_id": "general",
        "message": "m",
        "intent": "decision",
        "choices": [{"id": " ", "label": "Choice"}],
    }))
    .unwrap();
    assert_eq!(
        chat.into_request().unwrap_err(),
        "a choice requires a nonblank id and label"
    );

    for (raw, expected) in [
        (
            serde_json::json!({"message_id": "private-message-id", "text": "answer"}),
            "message_id must be msg_ followed by 32 lowercase hex digits",
        ),
        (
            serde_json::json!({
                "message_id": "msg_00000000000000000000000000000000"
            }),
            "answer requires exactly one of choice_id or text",
        ),
        (
            serde_json::json!({
                "message_id": "msg_00000000000000000000000000000000",
                "choice_id": "go",
                "text": "answer"
            }),
            "answer requires exactly one of choice_id or text",
        ),
    ] {
        let answer: AnswerMessageArgs = parse_arguments(raw).unwrap();
        assert_eq!(answer.into_parts().unwrap_err(), expected);
    }

    let doc_marker = "private-doc-marker/".repeat(32);
    let doc: UpdateDocArgs = parse_arguments(serde_json::json!({
        "doc_id": doc_marker,
        "markdown": "m",
        "expected_revision": 0,
    }))
    .unwrap();
    let error = doc.into_request().unwrap_err();
    assert!(!error.contains("private-doc-marker"), "{error}");
    assert!(error.len() < 300, "{error}");

    let claim: ClaimTaskArgs = parse_arguments(serde_json::json!({"slot_id": "slot-0"})).unwrap();
    assert_eq!(
        claim.into_request().unwrap_err(),
        "slot_id must be slot-1 through slot-256"
    );
    for slot in ["slot-1", "slot-256"] {
        let claim: ClaimTaskArgs = parse_arguments(serde_json::json!({"slot_id": slot})).unwrap();
        assert_eq!(
            claim.into_request().unwrap().slot_id.unwrap().as_str(),
            slot
        );
    }
}

#[test]
fn list_task_limit_uses_the_shared_http_bound() {
    let args = |limit| ListTasksArgs {
        limit,
        status: None,
        parent_task_id: None,
        space_id: None,
        claimed_worker_id: None,
        owner_worker_id: None,
        archived: None,
        cursor: None,
    };
    assert_eq!(
        args(Some(MAX_TASK_LIST_LIMIT))
            .into_query(None)
            .unwrap()
            .limit,
        Some(MAX_TASK_LIST_LIMIT)
    );
    assert_eq!(
        args(Some(MAX_TASK_LIST_LIMIT + 1))
            .into_query(None)
            .unwrap_err(),
        format!("limit must be between 1 and {MAX_TASK_LIST_LIMIT}, got 2001")
    );
    assert_eq!(
        args(Some(10))
            .into_query(Some(crate::DEFAULT_TASK_LIST_LIMIT))
            .unwrap()
            .limit,
        Some(10)
    );
    assert_eq!(
        args(None)
            .into_query(Some(crate::DEFAULT_TASK_LIST_LIMIT))
            .unwrap()
            .limit,
        Some(crate::DEFAULT_TASK_LIST_LIMIT)
    );
}

#[test]
fn list_task_cursor_is_validated_and_preserved() {
    let cursor = TaskCursor {
        created_at_ms: 1_700_000_000_123,
        id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
    }
    .encode();
    let args: ListTasksArgs =
        serde_json::from_value(serde_json::json!({"cursor": cursor})).unwrap();
    assert_eq!(
        args.into_query(None).unwrap().cursor.as_deref(),
        Some(cursor.as_str())
    );

    for malformed in [
        "nope",
        "01:ABCDEFGHJKMNPQRS",
        "+1:ABCDEFGHJKMNPQRS",
        "-0:ABCDEFGHJKMNPQRS",
    ] {
        let args: ListTasksArgs =
            serde_json::from_value(serde_json::json!({"cursor": malformed})).unwrap();
        assert_eq!(
            args.into_query(None).unwrap_err(),
            "cursor is not a cursor this Hub issued",
            "{malformed:?}"
        );
    }
}

#[test]
fn chat_decision_choices_use_the_shared_inbox_choice_shape() {
    let (_, request, _) = ChatPostArgs {
        space_id: "general".into(),
        message: "pick one".into(),
        from_task_id: None,
        intent: Some("decision".into()),
        choices: vec![InboxChoice {
            id: "a".into(),
            label: "Option A".into(),
        }],
        idempotency_key: None,
    }
    .into_request()
    .unwrap();
    assert_eq!(
        request.decision,
        Some(InboxDecision {
            choices: vec![InboxChoice {
                id: "a".into(),
                label: "Option A".into(),
            }],
        })
    );
    let rejected = serde_json::from_str::<ChatPostArgs>(
        r#"{"space_id":"general","message":"m","intent":"decision","choices":[{"id":"a","label":"A","extra":1}]}"#,
    );
    assert!(rejected.is_err(), "choices reject unknown fields");
    let notice = ChatPostArgs {
        space_id: "general".into(),
        message: "m".into(),
        from_task_id: None,
        intent: Some("notice".into()),
        choices: vec![InboxChoice {
            id: "a".into(),
            label: "A".into(),
        }],
        idempotency_key: None,
    };
    assert_eq!(
        notice.into_request().unwrap_err(),
        "choices requires intent decision"
    );
}

#[test]
fn logging_set_level_validates_params_and_levels() {
    for level in [
        "debug",
        "info",
        "notice",
        "warning",
        "error",
        "critical",
        "alert",
        "emergency",
    ] {
        assert!(logging_set_level(Some(&serde_json::json!({"level": level}))).is_ok());
    }
    assert_eq!(logging_set_level(None).unwrap_err().0, -32602);
    assert_eq!(
        logging_set_level(Some(&serde_json::json!({"level": 1})))
            .unwrap_err()
            .0,
        -32602
    );
    assert_eq!(
        logging_set_level(Some(&serde_json::json!({"level": "verbose"})))
            .unwrap_err()
            .0,
        -32602
    );
}
