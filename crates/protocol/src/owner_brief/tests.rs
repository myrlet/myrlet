use super::*;
use crate::chat::{MessageSenderKind, SpaceMessage};
use crate::document::{Document, DocumentAuthor};
use crate::id::{SpaceId, TaskId, WorkerId};
use crate::inbox::{InboxChoice, InboxCursor, InboxDecision, InboxMessage};
use crate::inventory::{ExecutorInventory, WorkerInventory};
use crate::snapshot::{GlobalSnapshot, SnapshotTaskSummary, SnapshotWorker};
use crate::space::Space;
use crate::task::TaskStatus;
use crate::trust::{PermissionTier, WorkerApprovalStatus};

fn worker(id: &str, online: bool, slots: Option<u16>, active: u64) -> SnapshotWorker {
    SnapshotWorker {
        worker_id: WorkerId::new(id).unwrap(),
        online,
        revoked: false,
        approval: WorkerApprovalStatus::Approved,
        permission_tier: PermissionTier::Owner,
        draining: false,
        last_seen_at_ms: Some(10),
        active_tasks: active,
        inventory: slots.map(|slots| WorkerInventory {
            slots,
            capabilities: Vec::new(),
            executors: vec![ExecutorInventory::from(
                crate::inventory::ExecutorKind::Claude,
            )],
            os_family: None,
        }),
        unknown_capabilities: Vec::new(),
        name: Some(format!("worker-{id}")),
        metrics: Default::default(),
    }
}

fn summary(id: &str, space: &str, status: TaskStatus, updated_at_ms: i64) -> SnapshotTaskSummary {
    SnapshotTaskSummary {
        id: TaskId::new(id).unwrap(),
        parent_task_id: None,
        root_task_id: TaskId::new(id).unwrap(),
        depth: 0,
        source_task_id: None,
        dependencies: Vec::new(),
        blocked_by: Vec::new(),
        space_id: SpaceId::new(space),
        priority: crate::TaskPriority::Normal,
        role: None,
        title: format!("Task {id}"),
        status,
        created_at_ms: 1,
        updated_at_ms,
        finished_at_ms: None,
        archived_at_ms: None,
        claimed_worker_id: None,
        slot_id: None,
        executor_kind: None,
        claim_released_at_ms: None,
        worker_online: false,
        control_available: false,
        cancel_state: None,
        rounds: Default::default(),
        activity_count: 0,
        subtree: Default::default(),
    }
}

fn message(id: &str, space: &str, mentions: &[&str], created_at_ms: i64) -> SpaceMessage {
    SpaceMessage {
        id: id.to_owned(),
        space_id: SpaceId::new(space),
        sender_kind: MessageSenderKind::Task,
        sender_worker_id: Some(WorkerId::new("0000000000000001").unwrap()),
        task_id: Some(TaskId::new("0000000000000002").unwrap()),
        markdown: "note".into(),
        created_at_ms,
        decision: None,
        answer: None,
        withdrawn_at_ms: None,
        mentions: mentions.iter().map(|value| (*value).to_owned()).collect(),
        deliveries: Vec::new(),
        in_inbox: false,
        visibility: crate::chat::MessageVisibility::Space,
    }
}

fn decision_message(id: &str, task_id: &str, created_at_ms: i64, pending: bool) -> InboxMessage {
    InboxMessage {
        id: id.to_owned(),
        sender_worker_id: WorkerId::new("0000000000000001").unwrap(),
        task_id: TaskId::new(task_id).unwrap(),
        markdown: "choose".into(),
        created_at_ms,
        read_at_ms: None,
        decision: Some(InboxDecision {
            choices: vec![InboxChoice {
                id: "go".into(),
                label: "Go".into(),
            }],
        }),
        answer: None,
        withdrawn_at_ms: (!pending).then_some(created_at_ms + 1),
    }
}

#[test]
fn projects_workers_tasks_documents_decisions_and_mentions() {
    let snapshot = GlobalSnapshot {
        generated_at_ms: 100,
        tasks_truncated: true,
        total_tasks: 8,
        workers: vec![
            worker("0000000000000002", false, Some(4), 0),
            worker("0000000000000001", true, Some(4), 1),
        ],
        tasks: vec![
            summary("0000000000000011", "ops", TaskStatus::Running, 50),
            summary("0000000000000012", "ops", TaskStatus::Queued, 40),
            summary("0000000000000013", "ops", TaskStatus::Held, 30),
            summary("0000000000000014", "ops", TaskStatus::Idle, 20),
            summary("0000000000000015", "ops", TaskStatus::Failed, 10),
            summary("0000000000000016", "ops", TaskStatus::Finished, 5),
        ],
    };
    let spaces = vec![
        Space {
            id: SpaceId::new("general"),
            name: "General".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        },
        Space {
            id: SpaceId::new("ops"),
            name: "Operations".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        },
    ];
    let documents = vec![Document {
        id: "space:ops:board".into(),
        space_id: Some(SpaceId::new("ops")),
        markdown: "# Board".into(),
        revision: 3,
        updated_by: Some(DocumentAuthor::Admin),
        updated_at_ms: Some(99),
    }];
    let messages = vec![
        message(
            "msg_00000000000000000000000000000001",
            "general",
            &["owner"],
            10,
        ),
        message("msg_00000000000000000000000000000002", "general", &[], 30),
        message(
            "msg_00000000000000000000000000000003",
            "ops",
            &["admin"],
            20,
        ),
    ];
    let inbox = vec![
        decision_message(
            "msg_00000000000000000000000000000004",
            "0000000000000011",
            40,
            true,
        ),
        decision_message(
            "msg_00000000000000000000000000000005",
            "0000000000000012",
            60,
            true,
        ),
        decision_message(
            "msg_00000000000000000000000000000006",
            "0000000000000013",
            70,
            false,
        ),
    ];

    let brief = build_owner_brief(
        123,
        &snapshot,
        &spaces,
        &documents,
        &messages,
        OwnerBriefPendingInbox {
            messages: inbox,
            truncated: false,
            next_cursor: None,
        },
    );
    assert_eq!(brief.generated_at_ms, 123);
    assert!(brief.tasks_truncated);
    assert_eq!(brief.total_tasks, 8);
    assert_eq!(brief.workers.online.len(), 1);
    assert_eq!(
        brief.workers.online[0].worker_id.as_str(),
        "0000000000000001"
    );
    assert_eq!(brief.workers.online[0].slots, Some(4));
    assert_eq!(brief.workers.online[0].available_slots, Some(3));
    assert_eq!(brief.workers.offline.len(), 1);
    assert_eq!(
        brief.workers.offline[0].worker_id.as_str(),
        "0000000000000002"
    );

    assert_eq!(brief.spaces.len(), 2);
    let general = &brief.spaces[0];
    assert_eq!(general.id, SpaceId::new("general"));
    assert_eq!(general.documents.memory.id, "space:general:memory");
    assert_eq!(general.documents.memory.revision, 0);
    assert_eq!(general.documents.memory.updated_at_ms, None);
    let ops = &brief.spaces[1];
    assert_eq!(ops.documents.board.id, "space:ops:board");
    assert_eq!(ops.documents.board.revision, 3);
    assert_eq!(ops.documents.board.updated_at_ms, Some(99));
    assert_eq!(ops.documents.memory.id, "space:ops:memory");
    assert_eq!(ops.tasks.active.len(), 1);
    assert_eq!(ops.tasks.queued.len(), 1);
    assert_eq!(ops.tasks.held.len(), 1);
    assert_eq!(ops.tasks.idle.len(), 1);
    assert_eq!(ops.tasks.failed.len(), 1);
    assert_eq!(ops.tasks.active[0].status, TaskStatus::Running);

    assert_eq!(brief.pending_inbox_decisions.len(), 2);
    assert_eq!(brief.pending_inbox_decisions[0].created_at_ms, 60);
    assert_eq!(
        brief.pending_inbox_decisions[0].space_id,
        Some(SpaceId::new("ops"))
    );
    assert_eq!(brief.pending_inbox_decisions[0].choices[0].id, "go");
    assert_eq!(brief.recent_owner_mentions.len(), 2);
    assert_eq!(brief.recent_owner_mentions[0].created_at_ms, 20);
    assert_eq!(brief.recent_owner_mentions[1].created_at_ms, 10);
}

#[test]
fn recent_mentions_are_bounded_and_wire_keys_are_camel_case() {
    let snapshot = GlobalSnapshot {
        generated_at_ms: 1,
        tasks_truncated: false,
        total_tasks: 0,
        workers: Vec::new(),
        tasks: Vec::new(),
    };
    let messages: Vec<SpaceMessage> = (0..25)
        .map(|index| message(&format!("msg_{index:032}"), "general", &["owner"], index))
        .collect();
    let brief = build_owner_brief(
        1,
        &snapshot,
        &[Space {
            id: SpaceId::new("general"),
            name: "General".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        }],
        &[],
        &messages,
        OwnerBriefPendingInbox::default(),
    );
    assert_eq!(
        brief.recent_owner_mentions.len(),
        OWNER_BRIEF_RECENT_MENTION_LIMIT
    );
    assert_eq!(brief.recent_owner_mentions[0].created_at_ms, 24);
    let value = serde_json::to_value(&brief).unwrap();
    for key in [
        "generatedAtMs",
        "tasksTruncated",
        "totalTasks",
        "pendingInboxDecisions",
        "pendingInboxDecisionsTruncated",
        "pendingInboxDecisionsNextCursor",
        "recentOwnerMentions",
        "recentOwnerMentionsTruncated",
        "recentOwnerMentionsNextCursor",
    ] {
        assert!(value.get(key).is_some(), "missing {key}");
    }
    assert_eq!(
        value["spaces"][0]["documents"]["board"]["id"],
        "space:general:board"
    );
}
fn pending_decision(id: &str, created_at_ms: i64, markdown: &str) -> InboxMessage {
    let mut message = decision_message(id, "0000000000000011", created_at_ms, true);
    message.markdown = markdown.to_owned();
    message
}

#[test]
fn inbox_scan_filters_pending_bounds_decisions_and_exposes_continuation() {
    let page_one: Vec<InboxMessage> = (0..10)
        .map(|index| {
            pending_decision(
                &format!("msg_{:032x}", 1000 + index),
                200 - index,
                "decision",
            )
        })
        .chain(std::iter::once(decision_message(
            &format!("msg_{:032x}", 1099),
            "0000000000000011",
            190,
            false,
        )))
        .collect();
    let page_two: Vec<InboxMessage> = (10..20)
        .map(|index| {
            pending_decision(
                &format!("msg_{:032x}", 1000 + index),
                200 - index as i64,
                "decision",
            )
        })
        .collect();

    let mut scan = OwnerBriefInboxScan::new();
    assert_eq!(
        scan.ingest_page(None, page_one, Some("cursor-after-page-one".into())),
        OwnerBriefInboxStep::Continue
    );
    assert_eq!(
        scan.ingest_page(
            Some("cursor-after-page-one"),
            page_two,
            Some("cursor-after-page-two".into())
        ),
        OwnerBriefInboxStep::Truncated
    );
    let finished = scan.finish();
    let pending = finished.messages;
    let truncated = finished.truncated;
    let next_cursor = finished.next_cursor;
    assert_eq!(pending.len(), OWNER_BRIEF_PENDING_DECISION_LIMIT);
    assert!(truncated);
    let cursor = InboxCursor::decode(next_cursor.as_deref().expect("continuation cursor"))
        .expect("valid cursor");
    assert_eq!(cursor.id, format!("msg_{:032x}", 1019));
    assert_eq!(cursor.created_at_ms, 181);

    let remaining: Vec<InboxMessage> = (20..25)
        .map(|index| {
            pending_decision(
                &format!("msg_{:032x}", 1000 + index),
                200 - index as i64,
                "decision",
            )
        })
        .collect();
    let mut resumed = OwnerBriefInboxScan::new();
    assert_eq!(
        resumed.ingest_page(Some(&cursor.encode()), remaining, None),
        OwnerBriefInboxStep::Done
    );
    let finished = resumed.finish();
    let pending = finished.messages;
    let truncated = finished.truncated;
    let next_cursor = finished.next_cursor;
    assert_eq!(pending.len(), 5);
    assert!(!truncated);
    assert_eq!(next_cursor, None);
}

#[test]
fn inbox_scan_page_budget_and_repeated_cursor_terminate() {
    let mut scan = OwnerBriefInboxScan::new();
    for page in 0..OWNER_BRIEF_INBOX_PAGE_LIMIT {
        let id = format!("msg_{:032x}", 3000 + page);
        let outcome = scan.ingest_page(
            Some(&format!("cursor-{page}")),
            vec![decision_message(
                &id,
                "0000000000000011",
                page as i64,
                false,
            )],
            Some(format!("cursor-{}", page + 1)),
        );
        if page + 1 == OWNER_BRIEF_INBOX_PAGE_LIMIT {
            assert_eq!(outcome, OwnerBriefInboxStep::Truncated);
        } else {
            assert_eq!(outcome, OwnerBriefInboxStep::Continue);
        }
    }
    let finished = scan.finish();
    let pending = finished.messages;
    let truncated = finished.truncated;
    let next_cursor = finished.next_cursor;
    assert!(pending.is_empty());
    assert!(truncated);
    assert!(next_cursor.is_some());

    let mut repeated = OwnerBriefInboxScan::new();
    assert_eq!(
        repeated.ingest_page(Some("cursor-x"), Vec::new(), Some("cursor-x".into())),
        OwnerBriefInboxStep::Truncated
    );
    let finished = repeated.finish();
    let truncated = finished.truncated;
    let next_cursor = finished.next_cursor;
    assert!(truncated);
    assert_eq!(next_cursor, None);
}

#[test]
fn an_oversized_first_decision_advances_the_cursor_without_skipping_the_next() {
    let first = pending_decision(
        &format!("msg_{:032x}", 10),
        100,
        &"x".repeat(OWNER_BRIEF_PENDING_DECISION_BYTE_LIMIT),
    );
    let second = pending_decision(&format!("msg_{:032x}", 11), 99, "second");
    let mut scan = OwnerBriefInboxScan::new();
    assert_eq!(
        scan.ingest_page(None, vec![first.clone(), second.clone()], None),
        OwnerBriefInboxStep::Truncated
    );
    let result = scan.finish();
    assert_eq!(result.messages.as_slice(), std::slice::from_ref(&first));
    let cursor = result.next_cursor.unwrap();
    assert_eq!(InboxCursor::decode(&cursor).unwrap().id, first.id);
    let mut resumed = OwnerBriefInboxScan::new();
    assert_eq!(
        resumed.ingest_page(Some(&cursor), vec![second.clone()], None),
        OwnerBriefInboxStep::Done
    );
    assert_eq!(resumed.finish().messages, [second]);
}

#[test]
fn inbox_scan_byte_budget_stops_before_the_next_pending_decision() {
    let first_id = format!("msg_{:032x}", 4000);
    let first = pending_decision(
        &first_id,
        100,
        &"a".repeat(OWNER_BRIEF_PENDING_DECISION_BYTE_LIMIT - 512),
    );
    let second = pending_decision(&format!("msg_{:032x}", 4001), 99, &"b".repeat(1_000));
    let mut scan = OwnerBriefInboxScan::new();
    assert_eq!(
        scan.ingest_page(None, vec![first, second], None),
        OwnerBriefInboxStep::Truncated
    );
    let finished = scan.finish();
    let pending = finished.messages;
    let truncated = finished.truncated;
    let next_cursor = finished.next_cursor;
    assert_eq!(pending.len(), 1);
    assert!(truncated);
    let cursor = InboxCursor::decode(next_cursor.as_deref().expect("continuation cursor"))
        .expect("valid cursor");
    assert_eq!(cursor.id, first_id);
}

#[test]
fn owner_brief_wire_round_trip_preserves_nested_camel_case_shape() {
    let brief = OwnerBrief {
        generated_at_ms: 1_700_000_000_000,
        tasks_truncated: true,
        total_tasks: 5,
        workers: OwnerBriefWorkers {
            online: vec![OwnerBriefWorker {
                worker_id: WorkerId::new("0000000000000001").unwrap(),
                name: Some("dev".into()),
                permission_tier: PermissionTier::Owner,
                approval: WorkerApprovalStatus::Approved,
                draining: false,
                slots: Some(4),
                active_tasks: 5,
                available_slots: Some(0),
                last_seen_at_ms: Some(1234),
            }],
            offline: vec![OwnerBriefWorker {
                worker_id: WorkerId::new("0000000000000002").unwrap(),
                name: None,
                permission_tier: PermissionTier::Worker,
                approval: WorkerApprovalStatus::Pending,
                draining: true,
                slots: None,
                active_tasks: 0,
                available_slots: None,
                last_seen_at_ms: None,
            }],
        },
        spaces: vec![OwnerBriefSpace {
            id: SpaceId::new("ops"),
            name: "Operations".into(),
            documents: OwnerBriefDocuments {
                memory: OwnerBriefDocumentPointer {
                    id: "space:ops:memory".into(),
                    revision: 0,
                    updated_at_ms: None,
                },
                board: OwnerBriefDocumentPointer {
                    id: "space:ops:board".into(),
                    revision: 7,
                    updated_at_ms: Some(99),
                },
            },
            tasks: OwnerBriefSpaceTasks {
                active: vec![OwnerBriefTask {
                    id: TaskId::new("0000000000000011").unwrap(),
                    title: "Task".into(),
                    status: TaskStatus::Running,
                    updated_at_ms: 70,
                    claimed_worker_id: Some(WorkerId::new("0000000000000001").unwrap()),
                    slot_id: None,
                }],
                queued: Vec::new(),
                held: Vec::new(),
                idle: Vec::new(),
                failed: Vec::new(),
            },
        }],
        pending_inbox_decisions: vec![OwnerBriefInboxDecision {
            id: "msg_00000000000000000000000000000001".into(),
            task_id: TaskId::new("0000000000000011").unwrap(),
            space_id: None,
            created_at_ms: 50,
            markdown: "choose".into(),
            choices: vec![InboxChoice {
                id: "go".into(),
                label: "Go".into(),
            }],
        }],
        pending_inbox_decisions_truncated: true,
        pending_inbox_decisions_next_cursor: Some("cursor".into()),
        recent_owner_mentions: vec![OwnerBriefOwnerMention {
            id: "msg_00000000000000000000000000000002".into(),
            space_id: SpaceId::new("ops"),
            sender_kind: MessageSenderKind::Task,
            sender_worker_id: Some(WorkerId::new("0000000000000001").unwrap()),
            task_id: Some(TaskId::new("0000000000000011").unwrap()),
            markdown: "check the board".into(),
            mentions: vec!["owner".into()],
            in_inbox: false,
            created_at_ms: 60,
        }],
        recent_owner_mentions_truncated: true,
        recent_owner_mentions_next_cursor: Some("mention-cursor".into()),
    };
    let value = serde_json::to_value(&brief).unwrap();
    assert_eq!(
        value["workers"]["online"][0]["workerId"],
        "0000000000000001"
    );
    assert_eq!(value["workers"]["online"][0]["permissionTier"], "owner");
    assert_eq!(value["workers"]["online"][0]["approval"], "approved");
    assert_eq!(value["workers"]["online"][0]["availableSlots"], 0);
    assert_eq!(
        value["workers"]["offline"][0]["slots"],
        serde_json::Value::Null
    );
    assert_eq!(
        value["workers"]["offline"][0]["lastSeenAtMs"],
        serde_json::Value::Null
    );
    assert_eq!(value["spaces"][0]["documents"]["board"]["updatedAtMs"], 99);
    assert_eq!(
        value["spaces"][0]["tasks"]["active"][0]["id"],
        "0000000000000011"
    );
    assert_eq!(value["spaces"][0]["tasks"]["active"][0]["updatedAtMs"], 70);
    assert_eq!(
        value["pendingInboxDecisions"][0]["spaceId"],
        serde_json::Value::Null
    );
    assert_eq!(
        value["pendingInboxDecisions"][0]["choices"][0]["label"],
        "Go"
    );
    assert_eq!(value["recentOwnerMentions"][0]["senderKind"], "task");
    assert_eq!(value["recentOwnerMentions"][0]["inInbox"], false);
    assert_eq!(serde_json::from_value::<OwnerBrief>(value).unwrap(), brief);
}

#[test]
fn owner_brief_wire_rejects_missing_fields_bad_ids_and_unknown_tokens() {
    let error = serde_json::from_str::<OwnerBrief>("{}")
        .unwrap_err()
        .to_string();
    assert!(error.contains("missing field"), "{error}");

    let bad_status = serde_json::json!({
        "id": "ABCDEFGHJKMNPQRS",
        "title": "Task",
        "status": "paused",
        "updatedAtMs": 1,
        "claimedWorkerId": null,
        "slotId": null
    });
    assert!(serde_json::from_value::<OwnerBriefTask>(bad_status).is_err());

    let bad_id = serde_json::json!({
        "id": "bad",
        "title": "Task",
        "status": "running",
        "updatedAtMs": 1,
        "claimedWorkerId": null,
        "slotId": null
    });
    assert!(serde_json::from_value::<OwnerBriefTask>(bad_id).is_err());
}

#[test]
fn mention_scan_filters_peer_chatter_and_continues_without_a_gap() {
    let space = SpaceId::new("general");
    let mut page_one: Vec<SpaceMessage> = (0..12)
        .map(|index| {
            message(
                &format!("msg_{:032x}", 1000 + index),
                "general",
                &["owner"],
                200 - index as i64,
            )
        })
        .collect();
    page_one.push(message(
        &format!("msg_{:032x}", 1999),
        "general",
        &["dev"],
        150,
    ));
    let page_two: Vec<SpaceMessage> = (12..25)
        .map(|index| {
            message(
                &format!("msg_{:032x}", 1000 + index),
                "general",
                &["admin"],
                200 - index as i64,
            )
        })
        .collect();

    let mut scan = OwnerBriefMentionScan::new();
    assert_eq!(
        scan.ingest_page(&space, None, page_one, Some("cursor-after-page-one".into())),
        OwnerBriefMentionPageStep::Continue
    );
    assert_eq!(
        scan.ingest_page(
            &space,
            Some("cursor-after-page-one"),
            page_two,
            Some("cursor-after-page-two".into())
        ),
        OwnerBriefMentionPageStep::Truncated
    );
    let first = scan.finish();
    assert_eq!(first.mentions.len(), OWNER_BRIEF_RECENT_MENTION_LIMIT);
    assert!(first.truncated);
    let peer = format!("msg_{:032x}", 1999);
    assert!(first.mentions.iter().all(|mention| mention.id != peer));
    let cursor =
        OwnerBriefMentionCursor::decode(first.next_cursor.as_deref().expect("continuation cursor"))
            .expect("valid continuation cursor");
    assert_eq!(cursor.space_id, space);
    let expected_before = format!("msg_{:032x}", 1019);
    assert_eq!(
        cursor.before.as_ref().map(|cursor| cursor.id.as_str()),
        Some(expected_before.as_str())
    );

    let remaining: Vec<SpaceMessage> = (20..25)
        .map(|index| {
            message(
                &format!("msg_{:032x}", 1000 + index),
                "general",
                &["owner"],
                200 - index as i64,
            )
        })
        .collect();
    let mut resumed = OwnerBriefMentionScan::new();
    assert_eq!(
        resumed.ingest_page(&space, Some(&cursor.encode()), remaining, None),
        OwnerBriefMentionPageStep::SpaceDone
    );
    let rest = resumed.finish();
    assert_eq!(rest.mentions.len(), 5);
    assert!(!rest.truncated);
    assert_eq!(rest.next_cursor, None);
}

#[test]
fn mention_scan_record_budget_stops_before_an_unprocessed_message() {
    let space = SpaceId::new("general");
    let mut page: Vec<SpaceMessage> = (0..OWNER_BRIEF_MENTION_RECORD_LIMIT)
        .map(|index| {
            message(
                &format!("msg_{:032x}", 2000 + index),
                "general",
                &["dev"],
                1000 - index as i64,
            )
        })
        .collect();
    let pending = message(&format!("msg_{:032x}", 2999), "general", &["owner"], 1);
    page.push(pending.clone());

    let mut scan = OwnerBriefMentionScan::new();
    assert_eq!(
        scan.ingest_page(&space, None, page, None),
        OwnerBriefMentionPageStep::Truncated
    );
    let first = scan.finish();
    assert!(first.mentions.is_empty());
    let cursor =
        OwnerBriefMentionCursor::decode(first.next_cursor.as_deref().expect("continuation cursor"))
            .unwrap();
    let expected_before = format!("msg_{:032x}", 2000 + OWNER_BRIEF_MENTION_RECORD_LIMIT - 1);
    assert_eq!(
        cursor.before.as_ref().map(|cursor| cursor.id.as_str()),
        Some(expected_before.as_str())
    );

    let mut resumed = OwnerBriefMentionScan::new();
    assert_eq!(
        resumed.ingest_page(&space, Some(&cursor.encode()), vec![pending.clone()], None),
        OwnerBriefMentionPageStep::SpaceDone
    );
    let rest = resumed.finish();
    assert_eq!(rest.mentions.len(), 1);
    assert_eq!(rest.mentions[0].id, pending.id);
    assert!(!rest.truncated);
}

#[test]
fn inbox_scan_exact_byte_budget_keeps_the_boundary_decision_and_stops_after_it() {
    let id = format!("msg_{:032x}", 5000);
    // `pending_decision_bytes` counts the id, markdown, choice id/label, and 64 bytes of framing.
    let boundary = pending_decision(
        &id,
        100,
        &"a".repeat(OWNER_BRIEF_PENDING_DECISION_BYTE_LIMIT - 104),
    );
    let after = pending_decision(&format!("msg_{:032x}", 5001), 99, "after");

    let mut scan = OwnerBriefInboxScan::new();
    assert_eq!(
        scan.ingest_page(None, vec![boundary.clone(), after], None),
        OwnerBriefInboxStep::Truncated
    );
    let finished = scan.finish();
    assert_eq!(finished.messages, vec![boundary.clone()]);
    assert!(finished.truncated);
    let cursor = InboxCursor::decode(finished.next_cursor.as_deref().expect("continuation"))
        .expect("valid cursor");
    assert_eq!(cursor.id, id);

    let mut exact = OwnerBriefInboxScan::new();
    assert_eq!(
        exact.ingest_page(None, vec![boundary], None),
        OwnerBriefInboxStep::Done
    );
    let finished = exact.finish();
    assert_eq!(finished.messages.len(), 1);
    assert!(!finished.truncated);
    assert_eq!(finished.next_cursor, None);
}

#[test]
fn inbox_scan_handles_empty_pages_and_an_explicit_time_budget_stop() {
    let mut scan = OwnerBriefInboxScan::new();
    assert_eq!(
        scan.ingest_page(Some("c1"), Vec::new(), Some("c2".into())),
        OwnerBriefInboxStep::Continue
    );
    assert_eq!(
        scan.ingest_page(Some("c2"), Vec::new(), None),
        OwnerBriefInboxStep::Done
    );
    let finished = scan.finish();
    assert!(finished.messages.is_empty());
    assert!(!finished.truncated);
    assert_eq!(finished.next_cursor, None);

    let mut stopped = OwnerBriefInboxScan::new();
    stopped.stop_with_cursor(Some("resume-here".into()));
    let finished = stopped.finish();
    assert!(finished.messages.is_empty());
    assert!(finished.truncated);
    assert_eq!(finished.next_cursor.as_deref(), Some("resume-here"));
}

#[test]
fn owner_brief_clamps_available_slots_and_sorts_equal_timestamps_by_id() {
    let snapshot = GlobalSnapshot {
        generated_at_ms: 1,
        tasks_truncated: false,
        total_tasks: 3,
        workers: vec![
            worker("0000000000000001", true, Some(4), 9),
            worker("0000000000000002", true, None, 3),
        ],
        tasks: vec![
            summary("0000000000000022", "ops", TaskStatus::Running, 50),
            summary("0000000000000011", "ops", TaskStatus::Running, 50),
            summary("0000000000000033", "ops", TaskStatus::Queued, 50),
        ],
    };
    let brief = build_owner_brief(
        1,
        &snapshot,
        &[Space {
            id: SpaceId::new("ops"),
            name: "Operations".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        }],
        &[],
        &[],
        OwnerBriefPendingInbox::default(),
    );
    let online = &brief.workers.online;
    assert_eq!(online[0].worker_id.as_str(), "0000000000000001");
    assert_eq!(online[0].available_slots, Some(0));
    assert_eq!(online[1].worker_id.as_str(), "0000000000000002");
    assert_eq!(online[1].slots, None);
    assert_eq!(online[1].available_slots, None);
    let tasks = &brief.spaces[0].tasks;
    assert_eq!(
        tasks
            .active
            .iter()
            .map(|task| task.id.as_str())
            .collect::<Vec<_>>(),
        vec!["0000000000000011", "0000000000000022"]
    );
    assert_eq!(tasks.queued.len(), 1);
    assert_eq!(brief.total_tasks, 3);
}
