//! Space Chat persistence over the unified `messages` table: passive timeline entries,
//! mention resolution, Inbox projection, authorization, idempotency, and the two views.

use protocol::{
    CancelTaskRequest, CreateSpaceMessageRequest, InboxChoice, InboxDecision,
    MessageDeliveryOutcome, MessageSenderKind, MessageVisibility, PutRoleRequest,
    PutSpaceGrantRequest, RoleName, SpaceAccessLevel, SpaceId, TaskHandle,
};
use store::access::Coordinator;
use store::chat::{MentionResolution, SpaceMessagePreparation};
use store::inbox::AnswerPreparation;
use store::{HubStore, StoreError};

#[path = "common/mod.rs"]
mod common;

use common::space::create_named;
use common::task::{claim, claim_slot, definition, submit};
use common::worker::{enrolled, inventory, owner, pair_as};
use common::T0;

fn space(id: &str) -> SpaceId {
    SpaceId::new(id)
}

fn request(markdown: &str, from_task: Option<protocol::TaskId>) -> CreateSpaceMessageRequest {
    CreateSpaceMessageRequest {
        markdown: markdown.to_owned(),
        from_task_id: from_task,
        decision: None,
    }
}

fn owner_request(markdown: &str) -> CreateSpaceMessageRequest {
    request(markdown, None)
}

async fn create_role(store: &HubStore, name: &str, space_id: &str) {
    let request: PutRoleRequest = serde_json::from_value(serde_json::json!({
        "spaceId": space_id,
        "execution": {"completionPolicy": "manual"}
    }))
    .unwrap();
    store
        .put_role(RoleName::new(name).unwrap(), request, T0)
        .await
        .unwrap();
}

async fn grant(store: &HubStore, space_id: &str, worker_id: &protocol::WorkerId) {
    store
        .put_space_grant(
            space(space_id),
            worker_id.clone(),
            PutSpaceGrantRequest {
                level: SpaceAccessLevel::Collaborate,
            },
            T0,
        )
        .await
        .unwrap();
}

async fn enable_second_slot(store: &HubStore, worker_id: &protocol::WorkerId) {
    let mut inventory = inventory(&[]);
    inventory.slots = 2;
    store
        .record_inventory(worker_id.clone(), inventory, T0)
        .await
        .unwrap();
}

async fn ready(
    store: &HubStore,
    key: &str,
    caller: Coordinator,
    space_id: &SpaceId,
    request: &CreateSpaceMessageRequest,
) -> store::chat::SpaceMessagePreflight {
    match store
        .space_message_preflight(key.into(), caller, space_id.clone(), request.clone())
        .await
        .unwrap()
    {
        SpaceMessagePreparation::Replay(message) => {
            panic!("unexpected replay for {}", message.id)
        }
        SpaceMessagePreparation::Ready(plan) => plan,
    }
}

async fn record(
    store: &HubStore,
    key: &str,
    caller: Coordinator,
    plan: store::chat::SpaceMessagePreflight,
    deliveries: Vec<protocol::MessageDelivery>,
    now_ms: i64,
) -> protocol::SpaceMessage {
    store
        .space_message_record(key.into(), caller, plan, deliveries, now_ms)
        .await
        .unwrap()
        .0
}

#[tokio::test]
async fn a_passive_space_message_has_no_wake_route_and_stays_out_of_the_inbox() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, credential) = enrolled(&store).await;
    let task_id = submit(&store, "chat-source", definition("Source")).await;
    store
        .claim_task(worker_id.clone(), claim(&task_id), T0)
        .await
        .unwrap();
    let caller = Coordinator::worker(worker_id, &credential);
    let request = request("routine progress note", Some(task_id.clone()));

    let plan = ready(&store, "k1", caller.clone(), &space("general"), &request).await;
    assert_eq!(plan.sender.kind, MessageSenderKind::Task);
    assert!(!plan.in_inbox);
    assert!(plan.resolutions.is_empty());

    let message = record(&store, "k1", caller.clone(), plan, Vec::new(), T0 + 5).await;
    assert_eq!(message.space_id, space("general"));
    assert_eq!(message.sender_kind, MessageSenderKind::Task);
    assert_eq!(message.task_id.as_ref(), Some(&task_id));
    assert!(!message.in_inbox);
    assert_eq!(message.visibility, MessageVisibility::Space);
    assert!(message.deliveries.is_empty());

    let chat = store
        .space_message_list(Coordinator::admin(), space("general"), 20, None)
        .await
        .unwrap();
    assert_eq!(chat.messages, vec![message.clone()]);
    let inbox = store
        .inbox_list(Coordinator::admin(), 20, None)
        .await
        .unwrap();
    assert!(
        inbox.messages.is_empty(),
        "a passive chat post must not enter the Inbox"
    );
}

#[tokio::test]
async fn chat_cursor_pages_equal_timestamps_in_descending_id_order() {
    let store = HubStore::open_in_memory().unwrap();
    let caller = Coordinator::admin();
    let general = space("general");
    let mut expected = Vec::new();
    for key in ["first", "second", "third", "fourth"] {
        let plan = ready(&store, key, caller.clone(), &general, &owner_request(key)).await;
        expected.push(record(&store, key, caller.clone(), plan, Vec::new(), T0).await);
    }
    expected.sort_by(|left, right| right.id.cmp(&left.id));
    let first = store
        .space_message_list(caller.clone(), general.clone(), 2, None)
        .await
        .unwrap();
    assert_eq!(first.messages, expected[..2]);
    let before = protocol::SpaceMessageCursor::decode(&first.next_cursor.unwrap()).unwrap();
    let newest_plan = ready(
        &store,
        "newest",
        caller.clone(),
        &general,
        &owner_request("newest"),
    )
    .await;
    let newest = record(
        &store,
        "newest",
        caller.clone(),
        newest_plan,
        Vec::new(),
        T0 + 1,
    )
    .await;
    let second = store
        .space_message_list(caller.clone(), general.clone(), 2, Some(before))
        .await
        .unwrap();
    assert_eq!(second.messages, expected[2..]);
    assert!(second.next_cursor.is_none());
    let latest = store
        .space_message_list(caller, general, 1, None)
        .await
        .unwrap();
    assert_eq!(latest.messages, vec![newest]);
}

#[tokio::test]
async fn task_owner_or_decision_mentions_project_to_inbox_while_admin_and_owner_posts_do_not() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, credential) = enrolled(&store).await;
    let (owner_id, owner_credential) = owner(&store).await;
    let task_id = submit(&store, "chat-inbox-source", definition("Source")).await;
    store
        .claim_task(worker_id.clone(), claim(&task_id), T0)
        .await
        .unwrap();
    let caller = Coordinator::worker(worker_id.clone(), &credential);

    // Task sender mentioning @owner sets in_inbox and records an inbox delivery.
    let owner_mention = request("please look @owner", Some(task_id.clone()));
    let plan = ready(
        &store,
        "k-owner",
        caller.clone(),
        &space("general"),
        &owner_mention,
    )
    .await;
    assert!(plan.in_inbox);
    assert_eq!(
        plan.resolutions,
        vec![MentionResolution::Immediate {
            target: "owner".into(),
            outcome: MessageDeliveryOutcome::Inbox,
        }]
    );
    let deliveries = vec![protocol::MessageDelivery {
        target: "owner".into(),
        outcome: MessageDeliveryOutcome::Inbox,
        request_id: None,
    }];
    let task_message = record(&store, "k-owner", caller.clone(), plan, deliveries, T0 + 1).await;
    assert!(task_message.in_inbox);
    let inbox = store
        .inbox_list(Coordinator::admin(), 20, None)
        .await
        .unwrap();
    assert_eq!(inbox.messages.len(), 1);
    assert_eq!(inbox.messages[0].id, task_message.id);

    // A task decision request without an @owner still projects to Inbox.
    let decision_request = CreateSpaceMessageRequest {
        markdown: "choose one".into(),
        from_task_id: Some(task_id),
        decision: Some(InboxDecision {
            choices: vec![InboxChoice {
                id: "yes".into(),
                label: "Yes".into(),
            }],
        }),
    };
    let plan = ready(
        &store,
        "k-decision",
        caller.clone(),
        &space("general"),
        &decision_request,
    )
    .await;
    assert!(plan.in_inbox);
    let decision_message = record(
        &store,
        "k-decision",
        caller.clone(),
        plan,
        Vec::new(),
        T0 + 2,
    )
    .await;
    assert!(decision_message.in_inbox);
    assert_eq!(decision_message.decision.unwrap().choices[0].id, "yes");

    // A standalone Admin or Owner post mentioning @owner stays out of the inbox.
    for (key, actor, suffix) in [
        ("admin-owner", Coordinator::admin(), "admin"),
        (
            "owner-owner",
            Coordinator::worker(owner_id.clone(), &owner_credential),
            "owner",
        ),
    ] {
        let standalone = owner_request(&format!("note @owner from {suffix}"));
        let plan = ready(&store, key, actor.clone(), &space("general"), &standalone).await;
        assert!(!plan.in_inbox, "{suffix} posts never create Inbox entries");
        assert_eq!(
            plan.sender.kind,
            if suffix == "admin" {
                MessageSenderKind::Admin
            } else {
                MessageSenderKind::Owner
            }
        );
        assert_eq!(
            plan.resolutions,
            vec![MentionResolution::Immediate {
                target: "owner".into(),
                outcome: MessageDeliveryOutcome::Attention,
            }]
        );
        let message = record(
            &store,
            key,
            actor,
            plan,
            vec![protocol::MessageDelivery {
                target: "owner".into(),
                outcome: MessageDeliveryOutcome::Attention,
                request_id: None,
            }],
            T0 + 3,
        )
        .await;
        assert!(!message.in_inbox);
        assert!(matches!(
            message.sender_kind,
            MessageSenderKind::Admin | MessageSenderKind::Owner
        ));
    }
    let summary = store
        .inbox_summary(Coordinator::admin(), 20, None)
        .await
        .unwrap();
    assert_eq!(summary.tasks.len(), 1);
    assert_eq!(summary.tasks[0].unread_notice_count, 1);
    assert_eq!(summary.tasks[0].pending_decision_count, 1);
}

#[tokio::test]
async fn task_admin_mention_projects_to_inbox_while_standalone_admin_posts_stay_attention() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, credential) = enrolled(&store).await;
    let (owner_id, owner_credential) = owner(&store).await;
    let task_id = submit(&store, "chat-admin-source", definition("Source")).await;
    store
        .claim_task(worker_id.clone(), claim(&task_id), T0)
        .await
        .unwrap();
    let caller = Coordinator::worker(worker_id, &credential);

    // A Task sender mentioning @admin records the Inbox projection on the same row.
    let plan = ready(
        &store,
        "k-admin",
        caller.clone(),
        &space("general"),
        &request("needs an operator @admin", Some(task_id.clone())),
    )
    .await;
    assert!(plan.in_inbox);
    assert_eq!(
        plan.resolutions,
        vec![MentionResolution::Immediate {
            target: "admin".into(),
            outcome: MessageDeliveryOutcome::Inbox,
        }]
    );
    let task_message = record(
        &store,
        "k-admin",
        caller.clone(),
        plan,
        vec![protocol::MessageDelivery {
            target: "admin".into(),
            outcome: MessageDeliveryOutcome::Inbox,
            request_id: None,
        }],
        T0 + 1,
    )
    .await;
    assert!(task_message.in_inbox);
    assert_eq!(task_message.visibility, MessageVisibility::Space);

    // Mentions inside inline code are not mentions and never enter the Inbox.
    let code_plan = ready(
        &store,
        "k-code",
        caller.clone(),
        &space("general"),
        &request("docs mention `@admin` and `@owner`", Some(task_id)),
    )
    .await;
    assert!(!code_plan.in_inbox);
    assert!(code_plan.resolutions.is_empty());
    let code_message = record(&store, "k-code", caller, code_plan, Vec::new(), T0 + 2).await;
    assert!(!code_message.in_inbox);

    // Standalone Admin and Owner posts mentioning @admin stay out of the Inbox and record
    // an attention receipt instead.
    for (key, actor, kind) in [
        (
            "standalone-admin",
            Coordinator::admin(),
            MessageSenderKind::Admin,
        ),
        (
            "standalone-owner",
            Coordinator::worker(owner_id.clone(), &owner_credential),
            MessageSenderKind::Owner,
        ),
    ] {
        let plan = ready(
            &store,
            key,
            actor.clone(),
            &space("general"),
            &owner_request("operator note @admin"),
        )
        .await;
        assert!(!plan.in_inbox, "{kind:?} posts never create Inbox entries");
        assert_eq!(plan.sender.kind, kind);
        assert_eq!(
            plan.resolutions,
            vec![MentionResolution::Immediate {
                target: "admin".into(),
                outcome: MessageDeliveryOutcome::Attention,
            }]
        );
        let message = record(
            &store,
            key,
            actor,
            plan,
            vec![protocol::MessageDelivery {
                target: "admin".into(),
                outcome: MessageDeliveryOutcome::Attention,
                request_id: None,
            }],
            T0 + 3,
        )
        .await;
        assert!(!message.in_inbox);
        assert_eq!(message.sender_kind, kind);
    }

    let inbox = store
        .inbox_list(Coordinator::admin(), 20, None)
        .await
        .unwrap();
    assert_eq!(inbox.messages.len(), 1);
    assert_eq!(inbox.messages[0].id, task_message.id);
    let chat = store
        .space_message_list(Coordinator::admin(), space("general"), 20, None)
        .await
        .unwrap();
    assert_eq!(chat.messages.len(), 4);
    assert_eq!(chat.messages.iter().filter(|m| m.in_inbox).count(), 1);
}

#[tokio::test]
async fn mention_resolution_covers_handles_live_terminal_queued_unknown_and_duplicates() {
    let store = HubStore::open_in_memory().unwrap();
    create_named(&store, "ops", "Ops").await;
    let (worker_id, credential) = pair_as(&store, "0000000000000000").await;
    enable_second_slot(&store, &worker_id).await;
    store.approve_worker(worker_id.clone(), T0).await.unwrap();
    grant(&store, "ops", &worker_id).await;

    let mut source = definition("Source");
    source.space_id = space("ops");
    let source_id = submit(&store, "ops-source", source).await;
    store
        .claim_task(worker_id.clone(), claim(&source_id), T0)
        .await
        .unwrap();

    let mut target = definition("Target");
    target.space_id = space("ops");
    target.handle = Some(TaskHandle::new("review-a").unwrap());
    let prior_id = submit(&store, "ops-prior", target.clone()).await;
    store
        .cancel_task(
            "cancel-prior".into(),
            prior_id,
            CancelTaskRequest::default(),
            Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    let target_id = submit(&store, "ops-target", target).await;
    store
        .claim_task(worker_id.clone(), claim_slot(&target_id, "slot-2"), T0)
        .await
        .unwrap();

    let mut done = definition("Done");
    done.space_id = space("ops");
    done.handle = Some(TaskHandle::new("old-task").unwrap());
    let done_id = submit(&store, "ops-done", done).await;
    store
        .cancel_task(
            "cancel-done".into(),
            done_id.clone(),
            CancelTaskRequest::default(),
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap();

    let mut queued = definition("Queued");
    queued.space_id = space("ops");
    let queued_id = submit(&store, "ops-queued", queued).await;

    let caller = Coordinator::worker(worker_id, &credential);
    let markdown = format!(
        "@task:{target_id} @review-a @task:{done_id} @old-task @task:{queued_id} @missing-handle"
    );
    // Six mentions exceed the fixed bound first.
    assert!(matches!(
        store
            .space_message_preflight(
                "too-many".into(),
                caller.clone(),
                space("ops"),
                request(&markdown, Some(source_id.clone())),
            )
            .await,
        Err(StoreError::InvalidInput(_))
    ));

    let markdown =
        format!("@task:{target_id} @review-a @task:{done_id} @old-task @task:{queued_id}");
    let plan = ready(
        &store,
        "resolve",
        caller.clone(),
        &space("ops"),
        &request(&markdown, Some(source_id.clone())),
    )
    .await;
    assert_eq!(
        plan.resolutions,
        vec![
            MentionResolution::LiveTask {
                target: format!("task:{target_id}"),
                task_id: target_id.clone(),
            },
            MentionResolution::Immediate {
                target: "review-a".into(),
                outcome: MessageDeliveryOutcome::Rejected,
            },
            MentionResolution::Immediate {
                target: format!("task:{done_id}"),
                outcome: MessageDeliveryOutcome::SkippedFinished,
            },
            MentionResolution::Immediate {
                target: "old-task".into(),
                outcome: MessageDeliveryOutcome::SkippedFinished,
            },
            MentionResolution::Immediate {
                target: format!("task:{queued_id}"),
                outcome: MessageDeliveryOutcome::Rejected,
            },
        ]
    );

    // A reused handle selects the active task even alongside a missing handle.
    let plan = ready(
        &store,
        "unknown",
        caller.clone(),
        &space("ops"),
        &request("@review-a @missing-handle", Some(source_id)),
    )
    .await;
    assert_eq!(
        plan.resolutions,
        vec![
            MentionResolution::LiveTask {
                target: "review-a".into(),
                task_id: target_id,
            },
            MentionResolution::Immediate {
                target: "missing-handle".into(),
                outcome: MessageDeliveryOutcome::Rejected,
            },
        ]
    );
}

#[tokio::test]
async fn role_mentions_route_to_the_most_recent_live_task_in_the_same_space() {
    let store = HubStore::open_in_memory().unwrap();
    create_named(&store, "ops", "Ops").await;
    create_named(&store, "other", "Ops").await;
    let (worker_id, credential) = pair_as(&store, "0000000000000000").await;
    enable_second_slot(&store, &worker_id).await;
    store.approve_worker(worker_id.clone(), T0).await.unwrap();
    grant(&store, "ops", &worker_id).await;

    let role = "pr-reviewer";
    create_role(&store, role, "ops").await;

    let mut source = definition("Source");
    source.space_id = space("ops");
    let source_id = submit(&store, "ops-source", source).await;
    store
        .claim_task(worker_id.clone(), claim(&source_id), T0)
        .await
        .unwrap();

    let mut old_reviewer = definition("Old reviewer");
    old_reviewer.space_id = space("ops");
    old_reviewer.role = Some(RoleName::new(role).unwrap());
    let old_id = submit(&store, "ops-old-reviewer", old_reviewer).await;

    let mut new_reviewer = definition("New reviewer");
    new_reviewer.space_id = space("ops");
    new_reviewer.role = Some(RoleName::new(role).unwrap());
    let new_id = submit(&store, "ops-new-reviewer", new_reviewer).await;

    let mut latest_reviewer = definition("Latest reviewer");
    latest_reviewer.space_id = space("ops");
    latest_reviewer.role = Some(RoleName::new(role).unwrap());
    let latest_id = submit(&store, "ops-latest-reviewer", latest_reviewer).await;

    let other_reviewer: protocol::TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Other Space reviewer",
        "prompt": "do the thing",
        "spaceId": "other",
        "role": role,
    }))
    .unwrap();
    let other_id = submit(&store, "other-reviewer", other_reviewer).await;

    store
        .execute_test_sql(format!(
            "UPDATE tasks SET status = 'finished', updated_at_ms = 100 WHERE id = '{old_id}'; \
             UPDATE tasks SET status = 'running', updated_at_ms = 200 WHERE id = '{new_id}'; \
             UPDATE tasks SET status = 'idle', updated_at_ms = 300 WHERE id = '{latest_id}'; \
             UPDATE tasks SET status = 'running', updated_at_ms = 900 WHERE id = '{other_id}';"
        ))
        .await
        .unwrap();

    let caller = Coordinator::worker(worker_id, &credential);
    let markdown =
        format!("@role:{role}\n```\n@task:{other_id}\n@all\n```\nand `@admin` and ``@owner``");
    let plan = ready(
        &store,
        "role-live",
        caller.clone(),
        &space("ops"),
        &request(&markdown, Some(source_id.clone())),
    )
    .await;
    assert_eq!(plan.mentions, vec![format!("role:{role}")]);
    assert_eq!(
        plan.resolutions,
        vec![MentionResolution::LiveTask {
            target: format!("role:{role}"),
            task_id: latest_id.clone(),
        }]
    );

    // A complete timestamp tie falls through to the highest Task ID, matching the index order.
    let tied_id = if new_id.as_str() > latest_id.as_str() {
        &new_id
    } else {
        &latest_id
    };
    store
        .execute_test_sql(format!(
            "UPDATE tasks SET status = 'idle', updated_at_ms = 300, created_at_ms = 300 \
             WHERE id IN ('{new_id}', '{latest_id}');"
        ))
        .await
        .unwrap();
    let plan = ready(
        &store,
        "role-tie",
        caller.clone(),
        &space("ops"),
        &request(&format!("@role:{role}"), Some(source_id.clone())),
    )
    .await;
    assert_eq!(
        plan.resolutions,
        vec![MentionResolution::LiveTask {
            target: format!("role:{role}"),
            task_id: tied_id.clone(),
        }]
    );

    // Restore the updated-time distinction before checking fallback behavior.
    store
        .execute_test_sql(format!(
            "UPDATE tasks SET updated_at_ms = 200, created_at_ms = 200 WHERE id = '{new_id}'; \
             UPDATE tasks SET updated_at_ms = 300, created_at_ms = 300 WHERE id = '{latest_id}';"
        ))
        .await
        .unwrap();

    // Retiring the newest instance falls back to the remaining live Role Task.
    store
        .execute_test_sql(format!(
            "UPDATE tasks SET status = 'finished', updated_at_ms = 400 WHERE id = '{latest_id}';"
        ))
        .await
        .unwrap();
    let plan = ready(
        &store,
        "role-fallback",
        caller.clone(),
        &space("ops"),
        &request(&format!("@role:{role}"), Some(source_id.clone())),
    )
    .await;
    assert_eq!(
        plan.resolutions,
        vec![MentionResolution::LiveTask {
            target: format!("role:{role}"),
            task_id: new_id.clone(),
        }]
    );

    // With no running or idle Task for the Role, the receipt is an explicit rejection.
    store
        .execute_test_sql(format!(
            "UPDATE tasks SET status = 'closing' WHERE id = '{new_id}';"
        ))
        .await
        .unwrap();
    let plan = ready(
        &store,
        "role-none-live",
        caller.clone(),
        &space("ops"),
        &request(&format!("@role:{role}"), Some(source_id.clone())),
    )
    .await;
    assert_eq!(
        plan.resolutions,
        vec![MentionResolution::Immediate {
            target: format!("role:{role}"),
            outcome: MessageDeliveryOutcome::Rejected,
        }]
    );

    // An unknown Role also rejects rather than falling through to a handle or silently dropping.
    let plan = ready(
        &store,
        "role-unknown",
        caller,
        &space("ops"),
        &request("@role:missing-role", Some(source_id)),
    )
    .await;
    assert_eq!(
        plan.resolutions,
        vec![MentionResolution::Immediate {
            target: "role:missing-role".into(),
            outcome: MessageDeliveryOutcome::Rejected,
        }]
    );
}

#[tokio::test]
async fn chat_auth_requires_active_claim_collaborate_grant_and_read_access_for_lists() {
    let store = HubStore::open_in_memory().unwrap();
    create_named(&store, "ops", "Ops").await;
    let (worker_id, credential) = enrolled(&store).await;
    enable_second_slot(&store, &worker_id).await;
    let (owner_id, owner_credential) = owner(&store).await;
    let caller = Coordinator::worker(worker_id.clone(), &credential);

    // An ordinary Worker cannot post standalone.
    assert!(matches!(
        store
            .space_message_preflight(
                "standalone".into(),
                caller.clone(),
                space("general"),
                owner_request("hello"),
            )
            .await,
        Err(StoreError::Forbidden)
    ));

    // A Task in general cannot post into ops.
    let general_task = submit(&store, "general-task", definition("General")).await;
    store
        .claim_task(worker_id.clone(), claim(&general_task), T0)
        .await
        .unwrap();
    assert!(matches!(
        store
            .space_message_preflight(
                "wrong-space".into(),
                caller.clone(),
                space("ops"),
                request("cross space", Some(general_task)),
            )
            .await,
        Err(StoreError::NotFound)
    ));

    // A claimed Task in ops requires current collaborate authority.
    let mut ops_def = definition("Ops");
    ops_def.space_id = space("ops");
    let ops_task = submit(&store, "ops-task", ops_def).await;
    // Put grant before claiming, then revoke it; the retained claim stays readable but
    // Space Chat posting requires current collaborate.
    grant(&store, "ops", &worker_id).await;
    store
        .claim_task(worker_id.clone(), claim_slot(&ops_task, "slot-2"), T0)
        .await
        .unwrap();
    store
        .delete_space_grant(space("ops"), worker_id.clone(), T0 + 1)
        .await
        .unwrap();
    assert!(matches!(
        store
            .space_message_preflight(
                "revoked".into(),
                caller.clone(),
                space("ops"),
                request("still here", Some(ops_task.clone())),
            )
            .await,
        Err(StoreError::SpaceAccessDenied)
    ));

    // Admin can post and list any existing Space; missing Space is NotFound.
    let admin_post = ready(
        &store,
        "admin-post",
        Coordinator::admin(),
        &space("ops"),
        &owner_request("from admin"),
    )
    .await;
    record(
        &store,
        "admin-post",
        Coordinator::admin(),
        admin_post,
        Vec::new(),
        T0 + 2,
    )
    .await;
    assert_eq!(
        store
            .space_message_list(Coordinator::admin(), space("ops"), 20, None)
            .await
            .unwrap()
            .messages
            .len(),
        1
    );
    assert!(matches!(
        store
            .space_message_list(Coordinator::admin(), space("missing"), 20, None)
            .await,
        Err(StoreError::NotFound)
    ));

    // A Worker without a read/collaborate grant cannot see the timeline; a read grant makes
    // it visible. An Owner-tier Worker is global.
    assert!(matches!(
        store
            .space_message_list(caller.clone(), space("ops"), 20, None)
            .await,
        Err(StoreError::NotFound)
    ));
    store
        .put_space_grant(
            space("ops"),
            worker_id.clone(),
            PutSpaceGrantRequest {
                level: SpaceAccessLevel::Read,
            },
            T0 + 3,
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .space_message_list(caller.clone(), space("ops"), 20, None)
            .await
            .unwrap()
            .messages
            .len(),
        1
    );
    assert_eq!(
        store
            .space_message_list(
                Coordinator::worker(owner_id, &owner_credential),
                space("ops"),
                20,
                None,
            )
            .await
            .unwrap()
            .messages
            .len(),
        1
    );

    // A legacy Inbox message is inbox_only and excluded from Space Chat.
    store
        .inbox_create(
            "legacy-inbox".into(),
            Coordinator::worker(worker_id.clone(), &credential),
            protocol::CreateMessageRequest {
                markdown: "private report".into(),
                task_id: ops_task,
                decision: None,
            },
            T0 + 4,
        )
        .await
        .unwrap();
    let chat = store
        .space_message_list(Coordinator::admin(), space("ops"), 20, None)
        .await
        .unwrap();
    assert_eq!(
        chat.messages.len(),
        1,
        "inbox_only rows never appear in Space Chat"
    );
    let inbox = store
        .inbox_list(Coordinator::admin(), 20, None)
        .await
        .unwrap();
    assert_eq!(inbox.messages.len(), 1);
}

#[tokio::test]
async fn idempotency_replays_the_exact_message_and_conflicts_on_body_or_space_change() {
    let store = HubStore::open_in_memory().unwrap();
    create_named(&store, "ops", "Ops").await;
    let caller = Coordinator::admin();
    let request = owner_request("idempotent note");

    let plan = ready(
        &store,
        "same-key",
        caller.clone(),
        &space("general"),
        &request,
    )
    .await;
    let (first, event, replay) = store
        .space_message_record(
            "same-key".into(),
            caller.clone(),
            plan.clone(),
            Vec::new(),
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert!(
        event.is_none(),
        "passive messages emit no Inbox invalidation"
    );
    assert_eq!(first.space_id, space("general"));

    let (again, event, replay) = store
        .space_message_record("same-key".into(), caller.clone(), plan, Vec::new(), T0 + 2)
        .await
        .unwrap();
    assert!(replay);
    assert!(event.is_none());
    assert_eq!(again, first);

    assert!(matches!(
        store
            .space_message_preflight(
                "same-key".into(),
                caller.clone(),
                space("general"),
                owner_request("different body"),
            )
            .await,
        Err(StoreError::IdempotencyConflict)
    ));

    // The same key with the same body in another Space conflicts instead of replaying
    // the wrong Space's message.
    assert!(matches!(
        store
            .space_message_preflight("same-key".into(), caller, space("ops"), request,)
            .await,
        Err(StoreError::IdempotencyConflict)
    ));
}

#[tokio::test]
async fn a_chat_decision_message_can_be_answered_through_the_inbox_and_shows_in_chat() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, credential) = enrolled(&store).await;
    let task_id = submit(&store, "chat-decision", definition("Decision")).await;
    store
        .claim_task(worker_id.clone(), claim(&task_id), T0)
        .await
        .unwrap();
    let caller = Coordinator::worker(worker_id, &credential);
    let request = CreateSpaceMessageRequest {
        markdown: "choose @owner".into(),
        from_task_id: Some(task_id.clone()),
        decision: Some(InboxDecision {
            choices: vec![InboxChoice {
                id: "go".into(),
                label: "Go".into(),
            }],
        }),
    };
    let plan = ready(
        &store,
        "chat-decision",
        caller.clone(),
        &space("general"),
        &request,
    )
    .await;
    let message = record(
        &store,
        "chat-decision",
        caller,
        plan,
        vec![protocol::MessageDelivery {
            target: "owner".into(),
            outcome: MessageDeliveryOutcome::Inbox,
            request_id: None,
        }],
        T0 + 1,
    )
    .await;
    assert!(message.in_inbox);

    let request_answer = protocol::AnswerMessageRequest {
        choice_id: Some("go".into()),
        text: None,
    };
    let admin = Coordinator::admin();
    let preflight = store
        .inbox_answer_preflight(
            "answer-key".into(),
            admin.clone(),
            message.id.clone(),
            request_answer.clone(),
        )
        .await
        .unwrap();
    let responder = match preflight {
        AnswerPreparation::Ready(ready) => ready.responder,
        AnswerPreparation::Replay(_) => panic!("fresh decision should not replay"),
    };
    store
        .inbox_answer_record(
            "answer-key".into(),
            store::inbox::AnswerCommit {
                caller_scope: admin.idempotency_caller().to_owned(),
                responder,
            },
            message.id.clone(),
            request_answer,
            protocol::TaskControlReply {
                task_id,
                request_id: protocol::inbox_answer_request_id(&message.id),
                operation: protocol::ControlOperation::Append,
                outcome: protocol::ControlOutcome::Accepted,
                reason: None,
                round_number: None,
                starts_round: false,
            },
            T0 + 2,
        )
        .await
        .unwrap();
    let page = store
        .space_message_list(Coordinator::admin(), space("general"), 20, None)
        .await
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(
        page.messages[0]
            .answer
            .as_ref()
            .and_then(|answer| answer.choice_id.as_deref()),
        Some("go")
    );
}
