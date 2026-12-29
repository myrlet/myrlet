//! Focused serde compatibility and validation contracts for shared protocol DTOs.

use protocol::{
    generate_message_id, is_role_name, is_space_id, is_task_handle, parse_space, CancelState,
    ChatListArgs, CompletionPolicy, CreateSpaceMessageRequest, CreateSpaceRequest,
    DependencyCondition, ExecutorKind, InboxCursor, ListMessagesArgs, ListTasksArgs,
    MessageDeliveryOutcome, MessageSenderKind, MessageVisibility, MetricScope, OsFamily,
    PermissionTier, PutRoleRequest, PutSpaceGrantRequest, RoleDefinition, RoleName, RoleRecord,
    RoundEndReason, RunEndOutcome, SpaceAccessLevel, SpaceId, SpaceMessageCursor,
    SpaceValidationError, TaskCursor, TaskDefinition, TaskHandle, TaskId, TaskPriority, TaskStatus,
    WebhookSource, DEFAULT_TASK_LIST_LIMIT, MAX_INBOX_LIMIT, MAX_ROLE_NAME_CHARS,
    MAX_SPACE_ID_CHARS, MAX_SPACE_MESSAGE_LIMIT, MAX_TASK_HANDLE_CHARS, MAX_TASK_LIST_LIMIT,
};
use serde_json::{json, Value};

macro_rules! assert_wire_enum_round_trips {
    ($ty:ty; $($variant:expr => $wire:literal),+ $(,)?) => {
        $({
            let variant: $ty = $variant;
            let wire = Value::String($wire.to_owned());
            assert_eq!(
                serde_json::to_value(variant).unwrap(),
                wire,
                "serialized {}",
                stringify!($variant)
            );
            assert_eq!(
                serde_json::from_value::<$ty>(wire).unwrap(),
                variant,
                "deserialized {}",
                stringify!($variant)
            );
            assert_eq!(variant.as_str(), $wire);
            assert_eq!(<$ty>::parse($wire), Some(variant));
        })+
    };
}

#[test]
fn wire_token_enums_round_trip_through_serde() {
    assert_wire_enum_round_trips!(RunEndOutcome;
        RunEndOutcome::Completed => "completed",
        RunEndOutcome::Failed => "failed",
        RunEndOutcome::Interrupted => "interrupted",
    );
    assert_wire_enum_round_trips!(MetricScope;
        MetricScope::Container => "container",
        MetricScope::Vm => "vm",
        MetricScope::Host => "host",
    );
    assert_wire_enum_round_trips!(PermissionTier;
        PermissionTier::Worker => "worker",
        PermissionTier::Owner => "owner",
    );
    assert_wire_enum_round_trips!(MessageSenderKind;
        MessageSenderKind::Task => "task",
        MessageSenderKind::Owner => "owner",
        MessageSenderKind::Admin => "admin",
    );
    assert_wire_enum_round_trips!(MessageVisibility;
        MessageVisibility::Space => "space",
        MessageVisibility::InboxOnly => "inbox_only",
    );
    assert_wire_enum_round_trips!(MessageDeliveryOutcome;
        MessageDeliveryOutcome::Appended => "appended",
        MessageDeliveryOutcome::SkippedFinished => "skipped_finished",
        MessageDeliveryOutcome::Inbox => "inbox",
        MessageDeliveryOutcome::Attention => "attention",
        MessageDeliveryOutcome::RateLimited => "rate_limited",
        MessageDeliveryOutcome::Rejected => "rejected",
    );
    assert_wire_enum_round_trips!(TaskStatus;
        TaskStatus::Draft => "draft",
        TaskStatus::Held => "held",
        TaskStatus::Queued => "queued",
        TaskStatus::Starting => "starting",
        TaskStatus::Running => "running",
        TaskStatus::Idle => "idle",
        TaskStatus::Closing => "closing",
        TaskStatus::Finished => "finished",
        TaskStatus::Failed => "failed",
        TaskStatus::Cancelled => "cancelled",
    );
    assert_wire_enum_round_trips!(CompletionPolicy;
        CompletionPolicy::Auto => "auto",
        CompletionPolicy::Manual => "manual",
    );
    assert_wire_enum_round_trips!(TaskPriority;
        TaskPriority::Low => "low",
        TaskPriority::Normal => "normal",
        TaskPriority::High => "high",
    );
    assert_wire_enum_round_trips!(CancelState;
        CancelState::Confirmed => "confirmed",
        CancelState::Failed => "failed",
        CancelState::Uncertain => "uncertain",
        CancelState::Unsupported => "unsupported",
    );
    assert_wire_enum_round_trips!(DependencyCondition;
        DependencyCondition::Finished => "finished",
        DependencyCondition::Idle => "idle",
    );
    assert_wire_enum_round_trips!(SpaceAccessLevel;
        SpaceAccessLevel::Read => "read",
        SpaceAccessLevel::Collaborate => "collaborate",
    );
    assert_wire_enum_round_trips!(RoundEndReason;
        RoundEndReason::Idle => "idle",
        RoundEndReason::Closed => "closed",
        RoundEndReason::Terminated => "terminated",
        RoundEndReason::Cancelled => "cancelled",
        RoundEndReason::Timeout => "timeout",
        RoundEndReason::Interrupted => "interrupted",
    );
    assert_wire_enum_round_trips!(OsFamily;
        OsFamily::Linux => "linux",
        OsFamily::Macos => "macos",
        OsFamily::Windows => "windows",
        OsFamily::Android => "android",
        OsFamily::Ios => "ios",
    );
    assert_wire_enum_round_trips!(ExecutorKind;
        ExecutorKind::Claude => "claude",
        ExecutorKind::Codex => "codex",
        ExecutorKind::Pi => "pi",
        ExecutorKind::Acp => "acp",
        ExecutorKind::Process => "process",
    );
    assert_wire_enum_round_trips!(WebhookSource;
        WebhookSource::Static => "static",
        WebhookSource::Dynamic => "dynamic",
    );
}

#[test]
fn request_dtos_reject_unknown_fields() {
    for raw in [
        json!({"title":"t","prompt":"p","future":true}),
        json!({"title":"t","prompt":"p","role":"reviewer","future":true}),
        json!({"title":"t","prompt":"p","handle":"review-1","future":true}),
    ] {
        assert!(serde_json::from_value::<TaskDefinition>(raw).is_err());
    }
    assert!(serde_json::from_value::<PutRoleRequest>(
        json!({"description":"Reviews changes","future":true})
    )
    .is_err());
    assert!(serde_json::from_value::<CreateSpaceRequest>(
        json!({"id":"general","name":"General","future":true})
    )
    .is_err());
    assert!(
        serde_json::from_value::<PutSpaceGrantRequest>(json!({"level":"read","future":true}))
            .is_err()
    );
    assert!(serde_json::from_value::<CreateSpaceMessageRequest>(
        json!({"markdown":"hello","future":true})
    )
    .is_err());
}

#[test]
fn omitted_optional_fields_default_without_becoming_present_on_the_wire() {
    let task: TaskDefinition = serde_json::from_value(json!({"title":"Review the patch"})).unwrap();
    assert_eq!(task.space_id.as_str(), "general");
    assert_eq!(task.priority, TaskPriority::Normal);
    assert_eq!(task.prompt, "");
    assert_eq!(task.role, None);
    assert_eq!(task.handle, None);
    assert_eq!(task.client_ref, None);
    assert_eq!(task.parent_task_id, None);
    assert_eq!(task.source_task_id, None);

    let wire = serde_json::to_value(&task).unwrap();
    assert_eq!(wire["spaceId"], "general");
    for absent in ["priority", "role", "handle"] {
        assert!(
            wire.get(absent).is_none(),
            "{absent} must stay absent after a defaulted round trip"
        );
    }

    let explicit: TaskDefinition = serde_json::from_value(json!({
        "title":"Review the patch",
        "prompt":"Inspect the diff",
        "role":"reviewer",
        "handle":"review-1"
    }))
    .unwrap();
    let wire = serde_json::to_value(&explicit).unwrap();
    assert_eq!(wire["role"], "reviewer");
    assert_eq!(wire["handle"], "review-1");
    assert_eq!(
        serde_json::from_value::<TaskDefinition>(wire).unwrap(),
        explicit
    );
}

#[test]
fn role_records_allow_additive_fields_and_default_omitted_optionals() {
    let definition: RoleDefinition =
        serde_json::from_value(json!({"name":"reviewer","future":true})).unwrap();
    assert_eq!(definition.description, "");
    assert_eq!(definition.prompt_key, None);
    assert_eq!(definition.space_id, None);
    assert_eq!(definition.priority, TaskPriority::Normal);
    assert!(definition.tags.is_empty());
    assert_eq!(definition.routing, Default::default());
    assert_eq!(definition.execution, Default::default());
    assert!(serde_json::to_value(&definition)
        .unwrap()
        .get("future")
        .is_none());

    let record: RoleRecord = serde_json::from_value(json!({
        "name":"reviewer",
        "description":"",
        "tags":[],
        "routing":{},
        "execution":{},
        "createdAtMs":1,
        "updatedAtMs":2,
        "future":true
    }))
    .unwrap();
    assert_eq!(record.prompt_key, None);
    assert_eq!(record.space_id, None);
    assert_eq!(record.priority, TaskPriority::Normal);
    let wire = serde_json::to_value(&record).unwrap();
    assert!(wire.get("future").is_none());
    assert_eq!(wire["promptKey"], Value::Null);
    assert_eq!(wire["spaceId"], Value::Null);
}

#[test]
fn task_ids_require_the_exact_crockford_wire_shape() {
    let alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    for raw in [&alphabet[..16], &alphabet[16..]] {
        let task_id = TaskId::new(raw).unwrap();
        assert_eq!(task_id.as_str(), raw);
        assert_eq!(
            serde_json::from_value::<TaskId>(json!(raw)).unwrap(),
            task_id
        );
        assert_eq!(serde_json::to_value(task_id).unwrap(), json!(raw));
    }

    for raw in [
        "0".repeat(15),
        "0".repeat(17),
        "0123456789ABCDEI".to_owned(),
        "0123456789ABCDEL".to_owned(),
        "0123456789ABCDEO".to_owned(),
        "0123456789ABCDEU".to_owned(),
        "0123456789abcdef".to_owned(),
    ] {
        assert!(TaskId::new(&raw).is_err(), "{raw:?}");
        assert!(serde_json::from_value::<TaskId>(json!(raw)).is_err());
    }
    for raw in [Value::Null, json!(1), json!(["ABCDEFGHJKMNPQRS"])] {
        assert!(serde_json::from_value::<TaskId>(raw).is_err());
    }
}

#[test]
fn role_names_and_handles_enforce_exact_ascii_boundaries() {
    let max_role = "a".repeat(MAX_ROLE_NAME_CHARS);
    for valid in [
        "a",
        "0",
        "pr-reviewer",
        "review.1",
        "review_1",
        "a--b",
        &max_role,
    ] {
        assert!(is_role_name(valid), "{valid:?}");
        let name = RoleName::new(valid).unwrap();
        assert_eq!(serde_json::to_value(&name).unwrap(), json!(valid));
        assert_eq!(
            serde_json::from_value::<RoleName>(json!(valid)).unwrap(),
            name
        );
    }
    for invalid in [
        "",
        "-review",
        ".review",
        "_review",
        "Review",
        "review/name",
        "review:name",
        "réview",
        &"a".repeat(MAX_ROLE_NAME_CHARS + 1),
    ] {
        assert!(!is_role_name(invalid), "{invalid:?}");
        assert!(RoleName::new(invalid).is_err(), "{invalid:?}");
        assert!(serde_json::from_value::<RoleName>(json!(invalid)).is_err());
    }

    let max_handle = "a".repeat(MAX_TASK_HANDLE_CHARS);
    for valid in ["a", "0", "review-1", "a--b", "9-0", &max_handle] {
        assert!(is_task_handle(valid), "{valid:?}");
        let handle = TaskHandle::new(valid).unwrap();
        assert_eq!(serde_json::to_value(&handle).unwrap(), json!(valid));
        assert_eq!(
            serde_json::from_value::<TaskHandle>(json!(valid)).unwrap(),
            handle
        );
    }
    for invalid in [
        "",
        "-review",
        "review-",
        "Review",
        "review_1",
        "review.1",
        "review/1",
        "owner",
        "admin",
        "all",
        "task",
        &"a".repeat(MAX_TASK_HANDLE_CHARS + 1),
    ] {
        assert!(!is_task_handle(invalid), "{invalid:?}");
        assert!(TaskHandle::new(invalid).is_err(), "{invalid:?}");
        assert!(serde_json::from_value::<TaskHandle>(json!(invalid)).is_err());
    }
}

#[test]
fn space_ids_enforce_the_ascii_token_boundary() {
    let max = "z".repeat(MAX_SPACE_ID_CHARS);
    for valid in ["general", "A.z_0:+--", &max] {
        assert!(is_space_id(valid), "{valid:?}");
        let request = CreateSpaceRequest {
            id: SpaceId::new(valid),
            name: "Space".into(),
        };
        assert_eq!(request.validate(), Ok(()));
        assert_eq!(parse_space(valid).unwrap().as_str(), valid);
    }
    for invalid in [
        "",
        ".",
        "..",
        "space/name",
        "space name",
        "spacé",
        &"z".repeat(MAX_SPACE_ID_CHARS + 1),
    ] {
        assert!(!is_space_id(invalid), "{invalid:?}");
        let request = CreateSpaceRequest {
            id: SpaceId::new(invalid),
            name: "Space".into(),
        };
        assert_eq!(request.validate(), Err(SpaceValidationError::InvalidId));
        assert!(parse_space(invalid).is_err());
    }
}

#[test]
fn cursor_decoders_accept_only_canonical_issued_shapes() {
    let task_id = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    let message_id = generate_message_id();
    for created_at_ms in [i64::MIN, -1, 0, 1, i64::MAX] {
        let task = TaskCursor {
            created_at_ms,
            id: task_id.clone(),
        };
        assert_eq!(TaskCursor::decode(&task.encode()), Some(task));

        let chat = SpaceMessageCursor {
            created_at_ms,
            id: message_id.clone(),
        };
        assert_eq!(SpaceMessageCursor::decode(&chat.encode()), Some(chat));

        let inbox = InboxCursor {
            created_at_ms,
            id: message_id.clone(),
        };
        assert_eq!(InboxCursor::decode(&inbox.encode()), Some(inbox));
    }

    for raw in [
        format!("01:{task_id}"),
        format!("+1:{task_id}"),
        format!("-0:{task_id}"),
        format!("00:{task_id}"),
    ] {
        assert!(TaskCursor::decode(&raw).is_none(), "task cursor {raw:?}");
        let raw = raw.replace(task_id.as_str(), &message_id);
        assert!(
            SpaceMessageCursor::decode(&raw).is_none(),
            "chat cursor {raw:?}"
        );
        assert!(InboxCursor::decode(&raw).is_none(), "inbox cursor {raw:?}");
    }
}

#[test]
fn pagination_limits_accept_exact_bounds_and_reject_outside_values() {
    let tasks = |limit: Option<usize>| {
        let args: ListTasksArgs = serde_json::from_value(match limit {
            Some(limit) => json!({ "limit": limit }),
            None => json!({}),
        })
        .unwrap();
        args.into_query(None).map(|query| query.limit)
    };
    assert_eq!(tasks(Some(1)), Ok(Some(1)));
    assert_eq!(
        tasks(Some(MAX_TASK_LIST_LIMIT)),
        Ok(Some(MAX_TASK_LIST_LIMIT))
    );
    assert!(tasks(Some(0)).is_err());
    assert!(tasks(Some(MAX_TASK_LIST_LIMIT + 1)).is_err());
    let defaulted: ListTasksArgs = serde_json::from_value(json!({})).unwrap();
    assert_eq!(
        defaulted
            .into_query(Some(DEFAULT_TASK_LIST_LIMIT))
            .unwrap()
            .limit,
        Some(DEFAULT_TASK_LIST_LIMIT)
    );

    let chat = |limit: Option<u8>| {
        let args: ChatListArgs = serde_json::from_value(match limit {
            Some(limit) => json!({"space_id":"general", "limit":limit}),
            None => json!({"space_id":"general"}),
        })
        .unwrap();
        args.into_parts().map(|(_, limit, _)| limit)
    };
    assert_eq!(chat(Some(1)), Ok(Some(1)));
    assert_eq!(chat(Some(MAX_SPACE_MESSAGE_LIMIT as u8)), Ok(Some(50)));
    assert!(chat(Some(0)).is_err());
    assert!(chat(Some((MAX_SPACE_MESSAGE_LIMIT + 1) as u8)).is_err());
    assert_eq!(chat(None), Ok(None));

    let inbox = |limit: Option<u8>| {
        let args: ListMessagesArgs = serde_json::from_value(match limit {
            Some(limit) => json!({"limit":limit}),
            None => json!({}),
        })
        .unwrap();
        args.into_parts().map(|(limit, _)| limit)
    };
    assert_eq!(inbox(Some(1)), Ok(Some(1)));
    assert_eq!(inbox(Some(MAX_INBOX_LIMIT as u8)), Ok(Some(50)));
    assert!(inbox(Some(0)).is_err());
    assert!(inbox(Some((MAX_INBOX_LIMIT + 1) as u8)).is_err());
    assert_eq!(inbox(None), Ok(None));
}
