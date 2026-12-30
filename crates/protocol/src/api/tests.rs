use super::*;
use crate::credentials::WorkerCredentials;
use crate::id::{TaskId, WorkerId};
use crate::task::{TaskRecord, TaskStatus};

#[test]
fn pairing_and_enrollment_debug_redacts_plaintext_codes() {
    let request = PairWorkerRequest {
        enrollment_code: "pair-code-plaintext".into(),
        worker_id: None,
    };
    let debug = format!("{request:?}");
    assert!(debug.contains("<redacted>"), "{debug}");
    assert!(!debug.contains("pair-code-plaintext"), "{debug}");

    let response = CreateEnrollmentCodeResponse {
        enrollment_code: "enrollment-code-plaintext".into(),
        expires_at_ms: 1_700_000_000_000,
        suggested_worker_id: None,
        auto_approve: false,
    };
    let debug = format!("{response:?}");
    assert!(debug.contains("<redacted>"), "{debug}");
    assert!(!debug.contains("enrollment-code-plaintext"), "{debug}");
    assert!(debug.contains("1700000000000"), "{debug}");
}

#[test]
fn pair_and_rotate_responses_use_the_canonical_credentials_wire_shape() {
    let credentials = WorkerCredentials {
        worker_id: WorkerId::new("0000000000000000").unwrap(),
        credential: "bearer-plaintext".into(),
    };
    let wire = serde_json::to_value(&credentials).unwrap();
    assert_eq!(
        wire,
        serde_json::json!({
            "workerId": "0000000000000000",
            "credential": "bearer-plaintext",
        })
    );
    let round_trip: WorkerCredentials = serde_json::from_value(wire).unwrap();
    assert_eq!(round_trip, credentials);
    let debug = format!("{round_trip:?}");
    assert!(!debug.contains("bearer-plaintext"), "{debug}");
}

#[test]
fn pending_edits_cover_every_mutable_field_but_never_the_immutable_three() {
    let request: PendingTaskUpdate = serde_json::from_value(serde_json::json!({
        "title": "renamed",
        "prompt": "new prompt",
        "tags": ["x"],
        "input": null,
        "execution": { "timeoutSeconds": 30 },
    }))
    .unwrap();
    assert_eq!(request.title.as_deref(), Some("renamed"));
    assert_eq!(request.prompt.as_deref(), Some("new prompt"));
    // An explicit `null` clears the field; an absent field stays untouched.
    assert_eq!(request.input, Some(None));
    assert_eq!(request.expected_output, None);
    for immutable in ["parentTaskId", "sourceTaskId", "clientRef"] {
        let body = serde_json::json!({ immutable: "task_x", "title": "t" });
        assert!(
            serde_json::from_value::<PendingTaskUpdate>(body).is_err(),
            "{immutable} must never be editable"
        );
    }
}

#[test]
fn update_request_accepts_pending_fields_and_rejects_unknown_ones() {
    let request: PendingTaskUpdate = serde_json::from_str(
        r#"{"dependencies":[{"taskId":"ABCDEFGHJKMNPQRT","condition":"idle"}]}"#,
    )
    .unwrap();
    assert_eq!(
        request.dependencies,
        Some(vec![crate::Dependency::idle(
            TaskId::new("ABCDEFGHJKMNPQRT").unwrap()
        )])
    );
    assert!(request.routing.is_none());
    assert!(serde_json::from_str::<PendingTaskUpdate>(
        r#"{"unknownField":3,"dependencies":[{"taskId":"ABCDEFGHJKMNPQRT"}]}"#
    )
    .is_err());
    assert!(
        serde_json::from_str::<PendingTaskUpdate>(r#"{"dependencies":["ABCDEFGHJKMNPQRT"]}"#)
            .is_err()
    );
    assert!(serde_json::from_str::<PendingTaskUpdate>(r#"{"clientRef":"no"}"#).is_err());
}

#[test]
fn task_tree_direction_uses_canonical_wire_tokens() {
    assert_eq!(TaskTreeDirection::Ancestors.as_str(), "ancestors");
    assert_eq!(TaskTreeDirection::Descendants.as_str(), "descendants");
    assert_eq!(
        serde_json::to_string(&TaskTreeDirection::Ancestors).unwrap(),
        "\"ancestors\""
    );
}

#[test]
fn cancel_and_finish_and_owner_requests_reject_unknown_fields() {
    let cancel: CancelTaskRequest = serde_json::from_str(r#"{"reason":"stop"}"#).unwrap();
    assert_eq!(cancel.reason.as_deref(), Some("stop"));
    assert!(
        serde_json::from_str::<CancelTaskRequest>(r#"{"unknownField":3,"reason":"stop"}"#).is_err()
    );
    assert_eq!(
        serde_json::from_str::<TakeOwnershipRequest>("{}").unwrap(),
        TakeOwnershipRequest {}
    );
}

#[test]
fn cancel_reason_is_bounded_in_utf8_bytes() {
    // The bound is bytes, not characters: two-byte characters may fill it exactly.
    let boundary = CancelTaskRequest {
        reason: Some("é".repeat(MAX_CANCEL_REASON_BYTES / 2)),
    };
    assert_eq!(
        boundary.reason.as_ref().unwrap().len(),
        MAX_CANCEL_REASON_BYTES
    );
    assert!(boundary.validate().is_ok());
    assert!(CancelTaskRequest::default().validate().is_ok());

    let oversized = CancelTaskRequest {
        reason: Some("x".repeat(MAX_CANCEL_REASON_BYTES + 1)),
    };
    assert_eq!(
        oversized.validate(),
        Err(format!(
            "cancel reason exceeds the {MAX_CANCEL_REASON_BYTES} byte bound"
        ))
    );
}

#[test]
fn task_read_response_requires_a_full_task_record() {
    let record: TaskRecord = serde_json::from_str(include_str!(
        "../../../../apps/web/src/test/fixtures/protocol/task-record.json"
    ))
    .unwrap();
    let value = serde_json::to_value(TaskReadResponse::Full {
        task: record.clone(),
        related: Vec::new(),
        related_truncated: false,
    })
    .unwrap();
    assert_eq!(value["task"]["id"], record.id.as_str());
    assert!(value.get("related").is_some());
    assert!(value.get("summary").is_none());
    assert!(value.get("executionState").is_none());
    let decoded: TaskReadResponse = serde_json::from_value(value).unwrap();
    match decoded {
        TaskReadResponse::Full { task, .. } => assert_eq!(task.id, record.id),
    }
    assert!(serde_json::from_value::<TaskReadResponse>(serde_json::json!({})).is_err());
    assert!(
        serde_json::from_value::<TaskReadResponse>(serde_json::json!({
            "summary": {
                "id": "ABCDEFGHJKMNPQRT",
                "parentTaskId": null,
                "depth": 1,
                "dependencies": [],
                "blockedBy": [],
                "title": "Related",
                "status": "queued"
            }
        }))
        .is_err()
    );
}

#[test]
fn projected_task_writes_use_canonical_camel_case_statuses() {
    let counts = TaskStatusCounts {
        idle: 2,
        closing: 1,
        ..TaskStatusCounts::default()
    };
    let value = serde_json::to_value(&counts).unwrap();
    assert_eq!(value["idle"], 2);
    assert_eq!(value["closing"], 1);
    assert!(value.get("dispatched").is_none(), "the status is gone");
    let patch = PendingTaskUpdate {
        title: Some("renamed".into()),
        ..PendingTaskUpdate::default()
    };
    assert_eq!(serde_json::to_value(&patch).unwrap()["title"], "renamed");
}

#[test]
fn tri_state_task_updates_distinguish_absent_null_and_value() {
    let absent: PendingTaskUpdate = serde_json::from_str("{}").unwrap();
    assert_eq!(absent.input, None);
    assert_eq!(absent.expected_output, None);
    assert_eq!(absent.handle, None);

    let nulls: PendingTaskUpdate =
        serde_json::from_str(r#"{"input":null,"expectedOutput":null,"handle":null}"#).unwrap();
    assert_eq!(nulls.input, Some(None));
    assert_eq!(nulls.expected_output, Some(None));
    assert_eq!(nulls.handle, Some(None));
    let wire = serde_json::to_value(&nulls).unwrap();
    assert_eq!(wire["input"], serde_json::Value::Null);
    assert_eq!(wire["expectedOutput"], serde_json::Value::Null);
    assert_eq!(wire["handle"], serde_json::Value::Null);
    assert!(
        wire.get("title").is_none(),
        "unset fields stay off the wire"
    );
    assert_eq!(
        serde_json::from_value::<PendingTaskUpdate>(wire).unwrap(),
        nulls
    );

    let values: PendingTaskUpdate = serde_json::from_value(serde_json::json!({
        "input": { "x": 1 },
        "expectedOutput": "done",
        "execution": { "preferredModel": null, "timeoutSeconds": 30 },
        "routing": {
            "preferredWorkerId": "0000000000000001",
            "preferredExecutorKind": null,
            "preferredExecutorName": "claude"
        }
    }))
    .unwrap();
    assert_eq!(values.input, Some(Some(serde_json::json!({ "x": 1 }))));
    assert_eq!(
        values.expected_output,
        Some(Some(serde_json::json!("done")))
    );
    let execution = values.execution.as_ref().unwrap();
    assert_eq!(execution.preferred_model, Some(None));
    assert_eq!(execution.timeout_seconds, Some(Some(30)));
    let routing = values.routing.as_ref().unwrap();
    assert_eq!(
        routing.preferred_worker_id,
        Some(Some(WorkerId::new("0000000000000001").unwrap()))
    );
    assert_eq!(routing.preferred_executor_kind, Some(None));
    assert_eq!(routing.preferred_executor_name, Some(Some("claude".into())));
    let wire = serde_json::to_value(&values).unwrap();
    assert_eq!(wire["execution"]["preferredModel"], serde_json::Value::Null);
    assert_eq!(
        wire["routing"]["preferredExecutorKind"],
        serde_json::Value::Null
    );
    assert_eq!(
        serde_json::from_value::<PendingTaskUpdate>(wire).unwrap(),
        values
    );
}

#[test]
fn invalid_preferred_worker_id_names_the_wire_field() {
    let error = serde_json::from_str::<TaskRoutingUpdate>(r#"{"preferredWorkerId":"not-an-id"}"#)
        .unwrap_err()
        .to_string();
    assert!(error.contains("invalid `preferredWorkerId`"), "{error}");
    assert!(serde_json::from_str::<TaskRoutingUpdate>(r#"{"preferredWorkerId":7}"#).is_err());
}

#[test]
fn task_cursor_round_trips_and_rejects_malformed_values() {
    let cursor = TaskCursor {
        created_at_ms: 1_700_000_000_123,
        id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
    };
    let encoded = cursor.encode();
    assert_eq!(encoded, "1700000000123:ABCDEFGHJKMNPQRS");
    assert_eq!(TaskCursor::decode(&encoded), Some(cursor));
    let negative = TaskCursor {
        created_at_ms: -1,
        id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
    };
    assert_eq!(TaskCursor::decode(&negative.encode()), Some(negative));
    for malformed in [
        "",
        ":",
        "1700000000123",
        "not-a-number:ABCDEFGHJKMNPQRS",
        "1:ABCDEFGHJKMNPQRS:extra",
        "1:abcdefghjkmnpqrs",
        "1:ABCDEFGHJKMNPQRU",
        "1:AAAA",
        "1:",
    ] {
        assert!(TaskCursor::decode(malformed).is_none(), "{malformed:?}");
    }
}

#[test]
fn task_list_page_serializes_a_trailing_null_cursor_and_rejects_wrong_types() {
    let last_page = TaskListResponse {
        tasks: Vec::new(),
        total_tasks: 0,
        truncated: false,
        next_cursor: None,
    };
    let wire = serde_json::to_value(&last_page).unwrap();
    assert_eq!(wire["nextCursor"], serde_json::Value::Null);

    let malformed = r#"{"tasks":[],"totalTasks":0,"truncated":false,"nextCursor":42}"#;
    assert!(serde_json::from_str::<TaskListResponse>(malformed).is_err());
}

#[test]
fn archive_filter_and_tree_direction_use_canonical_wire_tokens() {
    for (filter, token) in [
        (TaskArchiveFilter::Include, "include"),
        (TaskArchiveFilter::Exclude, "exclude"),
        (TaskArchiveFilter::Only, "only"),
    ] {
        assert_eq!(filter.as_str(), token);
        assert_eq!(TaskArchiveFilter::parse(token), Some(filter));
    }
    assert_eq!(TaskArchiveFilter::default(), TaskArchiveFilter::Include);
    assert_eq!(TaskArchiveFilter::parse("archived"), None);

    for (direction, token) in [
        (TaskTreeDirection::Ancestors, "ancestors"),
        (TaskTreeDirection::Descendants, "descendants"),
    ] {
        assert_eq!(direction.as_str(), token);
        assert_eq!(
            serde_json::to_string(&direction).unwrap(),
            format!("\"{token}\"")
        );
        assert_eq!(
            serde_json::from_str::<TaskTreeDirection>(&format!("\"{token}\"")).unwrap(),
            direction
        );
    }
    assert!(serde_json::from_str::<TaskTreeDirection>("\"siblings\"").is_err());
}

#[test]
fn error_response_omits_absent_diagnostics_and_round_trips_present_ones() {
    let minimal = ErrorResponse {
        error: "InvalidInput".into(),
        message: "bad request".into(),
        hint: None,
        field: None,
        param: None,
        request_id: None,
        required_tier: None,
        current_tier: None,
        revision: None,
    };
    let value = serde_json::to_value(&minimal).unwrap();
    assert_eq!(
        value,
        serde_json::json!({ "error": "InvalidInput", "message": "bad request" })
    );
    assert_eq!(
        serde_json::from_value::<ErrorResponse>(value).unwrap(),
        minimal
    );

    let full = ErrorResponse {
        error: "Forbidden".into(),
        message: "denied".into(),
        hint: Some("use admin".into()),
        field: Some("title".into()),
        param: Some("limit".into()),
        request_id: Some("req-1".into()),
        required_tier: Some("admin".into()),
        current_tier: Some("worker".into()),
        revision: Some(3),
    };
    let value = serde_json::to_value(&full).unwrap();
    for (key, expected) in [
        ("hint", "use admin"),
        ("field", "title"),
        ("param", "limit"),
        ("requestId", "req-1"),
        ("requiredTier", "admin"),
        ("currentTier", "worker"),
    ] {
        assert_eq!(value[key], expected, "{key}");
    }
    assert_eq!(value["revision"], 3);
    assert_eq!(
        serde_json::from_value::<ErrorResponse>(value).unwrap(),
        full
    );
}

#[test]
fn enrollment_and_pair_wire_keeps_plaintext_on_the_wire_but_not_in_debug() {
    let create: CreateEnrollmentCodeRequest = serde_json::from_str(r#"{"ttlSeconds":60}"#).unwrap();
    assert_eq!(create.ttl_seconds, Some(60));
    assert_eq!(create.suggested_worker_id, None);
    assert!(!create.auto_approve);
    let value = serde_json::to_value(&create).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "ttlSeconds": 60,
            "suggestedWorkerId": null,
            "autoApprove": false
        })
    );
    assert_eq!(
        serde_json::from_value::<CreateEnrollmentCodeRequest>(value).unwrap(),
        create
    );
    for malformed in [
        r#"{"ttlSeconds":-1}"#,
        r#"{"ttlSeconds":"60"}"#,
        r#"{"unknown":true}"#,
    ] {
        assert!(
            serde_json::from_str::<CreateEnrollmentCodeRequest>(malformed).is_err(),
            "{malformed}"
        );
    }

    let response = CreateEnrollmentCodeResponse {
        enrollment_code: "secret-enrollment".into(),
        expires_at_ms: 99,
        suggested_worker_id: Some(WorkerId::new("0000000000000001").unwrap()),
        auto_approve: true,
    };
    let value = serde_json::to_value(&response).unwrap();
    assert_eq!(value["enrollmentCode"], "secret-enrollment");
    assert_eq!(value["autoApprove"], true);
    assert_eq!(
        serde_json::from_value::<CreateEnrollmentCodeResponse>(value).unwrap(),
        response
    );
    let debug = format!("{response:?}");
    assert!(!debug.contains("secret-enrollment"), "{debug}");
    assert!(debug.contains("0000000000000001"), "{debug}");

    let pair = PairWorkerRequest {
        enrollment_code: "secret-pair".into(),
        worker_id: Some(WorkerId::new("0000000000000001").unwrap()),
    };
    let value = serde_json::to_value(&pair).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "enrollmentCode": "secret-pair",
            "workerId": "0000000000000001"
        })
    );
    assert_eq!(
        serde_json::from_value::<PairWorkerRequest>(value).unwrap(),
        pair
    );
    let debug = format!("{pair:?}");
    assert!(!debug.contains("secret-pair"), "{debug}");
    assert!(debug.contains("<redacted>"), "{debug}");
    assert!(
        serde_json::from_str::<PairWorkerRequest>(r#"{"enrollmentCode":"x","extra":1}"#).is_err()
    );
    assert!(serde_json::from_str::<PairWorkerRequest>("{}").is_err());
}

#[test]
fn task_requests_and_responses_round_trip_and_reject_unknown_fields() {
    assert_eq!(
        serde_json::from_str::<TriggerTaskRequest>("{}").unwrap(),
        TriggerTaskRequest::default()
    );
    assert!(serde_json::from_str::<TriggerTaskRequest>(r#"{"x":1}"#).is_err());
    assert!(serde_json::from_str::<TakeOwnershipRequest>(r#"{"x":1}"#).is_err());
    assert_eq!(
        serde_json::to_string(&TriggerTaskRequest::default()).unwrap(),
        "{}"
    );
    assert_eq!(
        serde_json::to_string(&TakeOwnershipRequest::default()).unwrap(),
        "{}"
    );

    let cancel: CancelTaskRequest = serde_json::from_str(r#"{"reason":null}"#).unwrap();
    assert_eq!(cancel, CancelTaskRequest::default());
    assert_eq!(
        serde_json::to_value(&cancel).unwrap(),
        serde_json::json!({ "reason": null })
    );

    let receipt = TaskReceipt {
        id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        status: TaskStatus::Queued,
        owner_worker_id: Some(WorkerId::new("0000000000000001").unwrap()),
    };
    let submit = SubmitTaskResponse {
        task: receipt.clone(),
        eligible: true,
    };
    let value = serde_json::to_value(&submit).unwrap();
    assert_eq!(value["task"]["id"], "ABCDEFGHJKMNPQRS");
    assert_eq!(value["task"]["ownerWorkerId"], "0000000000000001");
    assert_eq!(value["task"]["status"], "queued");
    assert_eq!(value["eligible"], true);
    let decoded: SubmitTaskResponse = serde_json::from_value(value).unwrap();
    assert_eq!(decoded.task, receipt);
    assert!(decoded.eligible);

    let trigger = TriggerTaskResponse {
        task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        status: TaskStatus::Held,
    };
    let value = serde_json::to_value(&trigger).unwrap();
    assert_eq!(
        value,
        serde_json::json!({ "taskId": "ABCDEFGHJKMNPQRS", "status": "held" })
    );
    assert_eq!(
        serde_json::from_value::<TriggerTaskResponse>(value).unwrap(),
        trigger
    );
}

#[test]
fn task_list_defaults_and_contract_bounds_are_explicit() {
    let query = TaskListQuery::default();
    assert_eq!(query.status, None);
    assert_eq!(query.parent_task_id, None);
    assert_eq!(query.space_id, None);
    assert_eq!(query.claimed_worker_id, None);
    assert_eq!(query.owner_worker_id, None);
    assert_eq!(query.archived, TaskArchiveFilter::Include);
    assert_eq!(query.limit, None);
    assert_eq!(query.cursor, None);
    assert_eq!(MAX_REQUEST_BODY_BYTES, 2 * 1024 * 1024);
    assert_eq!(DEFAULT_TASK_LIST_LIMIT, 500);
    assert_eq!(MAX_TASK_LIST_LIMIT, 2_000);
}

#[test]
fn health_response_keeps_minimal_liveness_compatible_and_round_trips_identity() {
    let minimal: HealthResponse =
        serde_json::from_value(serde_json::json!({ "status": "ok" })).unwrap();
    assert_eq!(
        minimal,
        HealthResponse {
            status: "ok".into(),
            version: None,
            revision: None,
        }
    );
    assert_eq!(
        serde_json::to_value(&minimal).unwrap(),
        serde_json::json!({ "status": "ok" })
    );

    let full = HealthResponse {
        status: "ok".into(),
        version: Some("0.1.0".into()),
        revision: Some("abc123".into()),
    };
    assert_eq!(
        serde_json::to_value(&full).unwrap(),
        serde_json::json!({ "status": "ok", "version": "0.1.0", "revision": "abc123" })
    );
    assert_eq!(
        serde_json::from_value::<HealthResponse>(
            serde_json::json!({ "status": "ok", "version": "0.1.0", "revision": "abc123" })
        )
        .unwrap(),
        full
    );
}
