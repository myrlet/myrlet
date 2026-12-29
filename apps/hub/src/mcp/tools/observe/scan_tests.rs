use std::collections::HashSet;

use protocol::{
    CreateSpaceMessageRequest, CreateSpaceRequest, InboxCursor, SpaceId, SpaceMessage,
    UpdateMessageRequest, WatchChatMention, WatchDecision, MAX_INBOX_LIMIT,
    MAX_SPACE_MESSAGE_LIMIT,
};
use store::access::Coordinator;
use store::chat::SpaceMessagePreparation;

use super::{deadline_stops_scan, AttentionStep, AttentionWatcher, ScanBudget};
use crate::state::{now_ms, HubState};

#[tokio::test]
async fn a_new_space_reports_its_first_mention_once_without_replaying_history() {
    let (state, _home) = watch_state();
    let post = |space: &str| {
        crate::http::chat::create_space_message(
            &state,
            super::super::super::coordinator(),
            format!("mention-{space}"),
            SpaceId::new(space),
            protocol::CreateSpaceMessageRequest {
                markdown: "please check @owner".into(),
                from_task_id: None,
                decision: None,
            },
            None,
        )
    };
    post("general").await.unwrap();
    let mut watcher = AttentionWatcher::baseline(&state, None).await.unwrap();
    state
        .store
        .create_space(
            protocol::CreateSpaceRequest {
                id: SpaceId::new("ops"),
                name: "Operations".into(),
            },
            now_ms(),
        )
        .await
        .unwrap();
    let first = post("ops").await.unwrap();
    let mentions = chat_mentions_until_idle(&mut watcher, &state).await;
    assert_eq!(mentions.len(), 1);
    assert_eq!(mentions[0].id, first.id);
    assert!(chat_mentions_until_idle(&mut watcher, &state)
        .await
        .is_empty());
}

async fn chat_mentions_until_idle(
    watcher: &mut AttentionWatcher,
    state: &HubState,
) -> Vec<WatchChatMention> {
    let mut mentions = Vec::new();
    for _ in 0..16 {
        match watcher.step(state).await.unwrap() {
            AttentionStep::Continue => continue,
            AttentionStep::Idle => break,
            AttentionStep::Ready(decision) => {
                mentions = decision.chat_mentions;
                break;
            }
        }
    }
    mentions
}

fn watch_state() -> (HubState, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    let config = crate::config::HubConfig::load(Some(home.path())).unwrap();
    let state = HubState::new(
        config,
        std::sync::Arc::new(store::HubStore::open_in_memory().unwrap()),
    );
    (state, home)
}

fn budget(pages: usize, matches: usize, bytes: usize) -> ScanBudget {
    ScanBudget {
        pages,
        matches,
        bytes,
    }
}

async fn next_ready(watcher: &mut AttentionWatcher, state: &HubState) -> WatchDecision {
    for _ in 0..64 {
        match watcher.step(state).await.unwrap() {
            AttentionStep::Continue => continue,
            AttentionStep::Ready(decision) => return *decision,
            AttentionStep::Idle => panic!("attention scan returned Idle before a decision"),
        }
    }
    panic!("attention scan did not return a decision");
}

async fn resume_ready(
    state: &HubState,
    space: Option<SpaceId>,
    continuation: &str,
    scan_budget: ScanBudget,
) -> (AttentionWatcher, WatchDecision) {
    let mut watcher = AttentionWatcher::resume_with_budget(state, space, continuation, scan_budget)
        .await
        .unwrap();
    let decision = next_ready(&mut watcher, state).await;
    (watcher, decision)
}

fn message_ids(messages: &[protocol::WatchInboxMessage]) -> Vec<String> {
    messages.iter().map(|message| message.id.clone()).collect()
}

fn mention_ids(mentions: &[WatchChatMention]) -> Vec<String> {
    mentions.iter().map(|mention| mention.id.clone()).collect()
}

async fn create_chat_message(
    state: &HubState,
    space: &str,
    markdown: &str,
    created_at_ms: i64,
) -> SpaceMessage {
    let caller = Coordinator::admin();
    let key = format!("scan-chat-{space}-{created_at_ms}");
    let request = CreateSpaceMessageRequest {
        markdown: markdown.to_owned(),
        from_task_id: None,
        decision: None,
    };
    let plan = match state
        .store
        .space_message_preflight(key.clone(), caller.clone(), SpaceId::new(space), request)
        .await
        .unwrap()
    {
        SpaceMessagePreparation::Ready(plan) => plan,
        SpaceMessagePreparation::Replay(_) => panic!("unexpected Space Chat replay"),
    };
    state
        .store
        .space_message_record(key, caller, plan, Vec::new(), created_at_ms)
        .await
        .unwrap()
        .0
}

/// Walk one attention scan the way `watch_attention` does, expiring the deadline
/// after `steps_before_deadline` store polls. The scan must still return every
/// page opened before the deadline.
async fn drive_attention_past_deadline(
    watcher: &mut AttentionWatcher,
    state: &HubState,
    mut steps_before_deadline: usize,
) -> WatchDecision {
    let mut continued_after_deadline = false;
    for _ in 0..64 {
        let expired = steps_before_deadline == 0;
        if deadline_stops_scan(watcher.scan_in_flight(), expired) {
            assert!(
                continued_after_deadline,
                "deadline stopped an in-flight attention scan"
            );
            return watcher.deadline_decision();
        }
        if expired {
            continued_after_deadline = true;
        } else {
            steps_before_deadline -= 1;
        }
        match watcher.step(state).await.unwrap() {
            AttentionStep::Continue => continue,
            AttentionStep::Ready(decision) => {
                assert!(
                    continued_after_deadline,
                    "scan finished before a later page could outlive the deadline"
                );
                return *decision;
            }
            AttentionStep::Idle => {
                if expired {
                    return watcher.deadline_decision();
                }
            }
        }
    }
    panic!("attention scan did not finish");
}

async fn seed_attention_inbox(state: &HubState, count: usize) -> Vec<String> {
    use protocol::{ClaimTaskRequest, CreateMessageRequest, WorkerInventory};

    let store = &state.store;
    let issued = store
        .create_enrollment_code(Some(600), None, false, 1)
        .await
        .unwrap();
    let request = serde_json::from_value(serde_json::json!({
        "enrollmentCode": issued.enrollment_code,
        "workerId": "000000000000000A",
    }))
    .unwrap();
    let (paired, _) = store.redeem_pairing_code(request, 1).await.unwrap();
    let inventory: WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": [],
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap();
    store
        .record_inventory(paired.worker_id.clone(), inventory, 1)
        .await
        .unwrap();
    store
        .approve_worker(paired.worker_id.clone(), 1)
        .await
        .unwrap();
    let definition = serde_json::from_value(serde_json::json!({
        "title": "attention",
        "prompt": "do the thing"
    }))
    .unwrap();
    let task_id = store
        .create_task(
            "attention-inbox".into(),
            definition,
            Coordinator::admin(),
            2,
        )
        .await
        .unwrap()
        .0
        .id;
    store
        .claim_task(
            paired.worker_id.clone(),
            ClaimTaskRequest {
                task_id: task_id.clone(),
                slot_id: "slot-1".into(),
                executor_kind: None,
                capabilities: Vec::new(),
            },
            3,
        )
        .await
        .unwrap();
    let caller = Coordinator::worker(paired.worker_id, &paired.credential);
    let mut ids = Vec::with_capacity(count);
    for index in 0..count {
        let (message, _, _) = store
            .inbox_create(
                format!("attention-inbox-{index}"),
                caller.clone(),
                CreateMessageRequest {
                    markdown: format!("note {index}"),
                    task_id: task_id.clone(),
                    decision: None,
                },
                10_000 + index as i64,
            )
            .await
            .unwrap();
        ids.push(message.id);
    }
    ids
}

#[tokio::test]
async fn in_flight_multi_page_inbox_scan_keeps_the_tail_when_the_deadline_expires() {
    let (state, _home) = watch_state();
    let mut watcher = AttentionWatcher::baseline(&state, None).await.unwrap();
    let ids = seed_attention_inbox(&state, MAX_INBOX_LIMIT + 1).await;
    let decision = drive_attention_past_deadline(&mut watcher, &state, 1).await;
    let cursor = protocol::InboxCursor::decode(decision.inbox_cursor.as_deref().unwrap()).unwrap();
    assert_eq!(&cursor.id, ids.last().unwrap());
    assert_eq!(decision.messages.len(), ids.len());
    assert!(matches!(
        watcher.step(&state).await.unwrap(),
        AttentionStep::Idle
    ));
    let got: HashSet<_> = decision
        .messages
        .iter()
        .map(|message| message.id.as_str())
        .collect();
    assert_eq!(got.len(), ids.len());
    for id in &ids {
        assert!(got.contains(id.as_str()), "dropped inbox tail {id}");
    }
}

#[tokio::test]
async fn in_flight_multi_page_chat_scan_keeps_the_tail_when_the_deadline_expires() {
    let (state, _home) = watch_state();
    state
        .store
        .create_space(
            protocol::CreateSpaceRequest {
                id: SpaceId::new("ops"),
                name: "Operations".into(),
            },
            now_ms(),
        )
        .await
        .unwrap();
    let mut watcher = AttentionWatcher::baseline(&state, None).await.unwrap();
    let mut ids = Vec::with_capacity(MAX_SPACE_MESSAGE_LIMIT + 1);
    for index in 0..(MAX_SPACE_MESSAGE_LIMIT + 1) {
        let message = crate::http::chat::create_space_message(
            &state,
            super::super::super::coordinator(),
            format!("mention-{index}"),
            SpaceId::new("ops"),
            protocol::CreateSpaceMessageRequest {
                markdown: format!("please check @owner {index}"),
                from_task_id: None,
                decision: None,
            },
            None,
        )
        .await
        .unwrap();
        ids.push(message.id);
    }
    let decision = drive_attention_past_deadline(&mut watcher, &state, 1).await;
    assert!(decision.inbox_cursor.is_none());
    assert_eq!(decision.chat_mentions.len(), ids.len());
    assert!(chat_mentions_until_idle(&mut watcher, &state)
        .await
        .is_empty());
    let got: HashSet<_> = decision
        .chat_mentions
        .iter()
        .map(|message| message.id.as_str())
        .collect();
    assert_eq!(got.len(), ids.len());
    for id in &ids {
        assert!(got.contains(id.as_str()), "dropped chat tail {id}");
    }
}

#[tokio::test]
async fn page_budget_returns_continuation_and_resumes_multi_page_inbox_in_order() {
    let (state, _home) = watch_state();
    let scan_budget = budget(3, 1024, 64 * 1024);
    let mut watcher = AttentionWatcher::baseline_with_budget(&state, None, scan_budget)
        .await
        .unwrap();
    assert!(watcher.inbox_baseline.is_none());
    let ids = seed_attention_inbox(&state, MAX_INBOX_LIMIT * 2 + 1).await;

    let decision = drive_attention_past_deadline(&mut watcher, &state, 1).await;
    assert!(decision.continuation.is_some(), "{decision:?}");
    assert!(decision.inbox_cursor.is_none(), "{decision:?}");
    assert!(watcher.inbox_baseline.is_none());
    assert_eq!(decision.messages.len(), MAX_INBOX_LIMIT * 2);
    let expected_first: Vec<String> = ids
        .iter()
        .rev()
        .take(MAX_INBOX_LIMIT * 2)
        .cloned()
        .collect();
    assert_eq!(message_ids(&decision.messages), expected_first);

    let (resumed, last) = resume_ready(
        &state,
        None,
        decision.continuation.as_deref().unwrap(),
        scan_budget,
    )
    .await;
    assert!(last.continuation.is_none(), "{last:?}");
    assert_eq!(message_ids(&last.messages), vec![ids[0].clone()]);
    let final_cursor = InboxCursor::decode(last.inbox_cursor.as_deref().unwrap()).unwrap();
    assert_eq!(final_cursor.id, *ids.last().unwrap());
    assert!(resumed.inbox_baseline.is_some());

    let mut collected = message_ids(&decision.messages);
    collected.extend(message_ids(&last.messages));
    let expected: Vec<String> = ids.iter().rev().cloned().collect();
    assert_eq!(collected, expected);
    assert_eq!(collected.iter().collect::<HashSet<_>>().len(), ids.len());
}

#[tokio::test]
async fn match_budget_resumes_inbox_matches_in_order_exactly_once() {
    let (state, _home) = watch_state();
    let scan_budget = budget(8, 2, 64 * 1024);
    let mut watcher = AttentionWatcher::baseline_with_budget(&state, None, scan_budget)
        .await
        .unwrap();
    let ids = seed_attention_inbox(&state, 5).await;

    let first = next_ready(&mut watcher, &state).await;
    assert_eq!(
        message_ids(&first.messages),
        vec![ids[4].clone(), ids[3].clone()]
    );
    assert!(first.continuation.is_some(), "{first:?}");
    assert!(watcher.inbox_baseline.is_none());

    let (resumed_second, second) = resume_ready(
        &state,
        None,
        first.continuation.as_deref().unwrap(),
        scan_budget,
    )
    .await;
    assert_eq!(
        message_ids(&second.messages),
        vec![ids[2].clone(), ids[1].clone()]
    );
    assert!(second.continuation.is_some(), "{second:?}");
    assert!(resumed_second.inbox_baseline.is_none());

    let (resumed_third, third) = resume_ready(
        &state,
        None,
        second.continuation.as_deref().unwrap(),
        scan_budget,
    )
    .await;
    assert_eq!(message_ids(&third.messages), vec![ids[0].clone()]);
    assert!(third.continuation.is_none(), "{third:?}");
    assert!(resumed_third.inbox_baseline.is_some());

    let mut collected = message_ids(&first.messages);
    collected.extend(message_ids(&second.messages));
    collected.extend(message_ids(&third.messages));
    let expected: Vec<String> = ids.iter().rev().cloned().collect();
    assert_eq!(collected, expected);
}

#[tokio::test]
async fn byte_budget_retains_an_oversized_first_match_and_resumes_in_order() {
    let (state, _home) = watch_state();
    let scan_budget = budget(8, 64, 1);
    let mut watcher = AttentionWatcher::baseline_with_budget(&state, None, scan_budget)
        .await
        .unwrap();
    let ids = seed_attention_inbox(&state, 3).await;

    let first = next_ready(&mut watcher, &state).await;
    assert_eq!(message_ids(&first.messages), vec![ids[2].clone()]);
    assert!(first.continuation.is_some(), "{first:?}");
    assert!(watcher.inbox_baseline.is_none());

    let (resumed_second, second) = resume_ready(
        &state,
        None,
        first.continuation.as_deref().unwrap(),
        scan_budget,
    )
    .await;
    assert_eq!(message_ids(&second.messages), vec![ids[1].clone()]);
    assert!(second.continuation.is_some(), "{second:?}");
    assert!(resumed_second.inbox_baseline.is_none());

    let (resumed_third, third) = resume_ready(
        &state,
        None,
        second.continuation.as_deref().unwrap(),
        scan_budget,
    )
    .await;
    assert_eq!(message_ids(&third.messages), vec![ids[0].clone()]);
    assert!(resumed_third.inbox_baseline.is_some());

    // The byte budget was reached while the default Space still had an unread page.
    let mut resumed = AttentionWatcher::resume_with_budget(
        &state,
        None,
        third.continuation.as_deref().unwrap(),
        scan_budget,
    )
    .await
    .unwrap();
    assert!(
        matches!(resumed.step(&state).await.unwrap(), AttentionStep::Idle),
        "empty default Space must finish the scan"
    );
    assert!(resumed.inbox_baseline.is_some());

    let mut collected = message_ids(&first.messages);
    collected.extend(message_ids(&second.messages));
    collected.extend(message_ids(&third.messages));
    assert_eq!(collected, ids.iter().rev().cloned().collect::<Vec<_>>());
}

#[tokio::test]
async fn no_match_backlog_is_walked_iteratively_under_the_page_budget() {
    let (state, _home) = watch_state();
    let scan_budget = budget(2, 64, 64 * 1024);
    let mut watcher = AttentionWatcher::baseline_with_budget(&state, None, scan_budget)
        .await
        .unwrap();
    let ids = seed_attention_inbox(&state, MAX_INBOX_LIMIT * 2 + 1).await;
    for id in &ids {
        state
            .store
            .inbox_update(
                format!("mark-read-{id}"),
                Coordinator::admin(),
                id.clone(),
                UpdateMessageRequest::Read(true),
                20_000,
            )
            .await
            .unwrap();
    }

    let first = next_ready(&mut watcher, &state).await;
    assert!(first.timed_out(), "{first:?}");
    assert!(first.messages.is_empty(), "{first:?}");
    assert!(first.continuation.is_some(), "{first:?}");
    assert!(watcher.inbox_baseline.is_none());

    let mut resumed = AttentionWatcher::resume_with_budget(
        &state,
        None,
        first.continuation.as_deref().unwrap(),
        scan_budget,
    )
    .await
    .unwrap();
    let mut idle = false;
    for _ in 0..8 {
        match resumed.step(&state).await.unwrap() {
            AttentionStep::Continue => continue,
            AttentionStep::Idle => {
                idle = true;
                break;
            }
            AttentionStep::Ready(decision) => {
                panic!("unexpected decision after resume: {decision:?}")
            }
        }
    }
    assert!(
        idle,
        "no-match backlog did not finish under the resumable budget"
    );
    assert_eq!(
        resumed.inbox_baseline.as_ref().map(|(_, id)| id.as_str()),
        Some(ids.last().unwrap().as_str())
    );
}

#[tokio::test]
async fn page_budget_resumes_multi_page_chat_in_order_with_unadvanced_baseline() {
    let (state, _home) = watch_state();
    state
        .store
        .create_space(
            CreateSpaceRequest {
                id: SpaceId::new("ops"),
                name: "Operations".into(),
            },
            now_ms(),
        )
        .await
        .unwrap();
    let baseline = create_chat_message(&state, "ops", "baseline chatter", 20_000).await;
    let scan_budget = budget(2, 64, 64 * 1024);
    let space = Some(SpaceId::new("ops"));
    let mut watcher = AttentionWatcher::baseline_with_budget(&state, space.clone(), scan_budget)
        .await
        .unwrap();
    let mut messages = Vec::new();
    for index in 0..(MAX_SPACE_MESSAGE_LIMIT + 1) {
        messages.push(
            create_chat_message(
                &state,
                "ops",
                &format!("please check @owner {index}"),
                20_001 + index as i64,
            )
            .await,
        );
    }
    let ids: Vec<String> = messages.iter().map(|message| message.id.clone()).collect();

    let first = next_ready(&mut watcher, &state).await;
    let expected_first: Vec<String> = ids
        .iter()
        .rev()
        .take(MAX_SPACE_MESSAGE_LIMIT)
        .cloned()
        .collect();
    assert_eq!(mention_ids(&first.chat_mentions), expected_first);
    assert!(first.continuation.is_some(), "{first:?}");
    assert!(first.inbox_cursor.is_none(), "{first:?}");
    assert_eq!(
        watcher.chat_baselines.get("ops").cloned(),
        Some((baseline.created_at_ms, baseline.id.clone()))
    );

    let (resumed, second) = resume_ready(
        &state,
        space,
        first.continuation.as_deref().unwrap(),
        scan_budget,
    )
    .await;
    assert_eq!(mention_ids(&second.chat_mentions), vec![ids[0].clone()]);
    assert!(second.continuation.is_none(), "{second:?}");
    let newest = messages.last().unwrap();
    assert_eq!(
        resumed.chat_baselines.get("ops").cloned(),
        Some((newest.created_at_ms, newest.id.clone()))
    );
}

#[tokio::test]
async fn match_budget_resumes_chat_mid_page_in_order_exactly_once() {
    let (state, _home) = watch_state();
    state
        .store
        .create_space(
            CreateSpaceRequest {
                id: SpaceId::new("ops"),
                name: "Operations".into(),
            },
            now_ms(),
        )
        .await
        .unwrap();
    let baseline = create_chat_message(&state, "ops", "baseline chatter", 22_000).await;
    let scan_budget = budget(8, 2, 64 * 1024);
    let space = Some(SpaceId::new("ops"));
    let mut watcher = AttentionWatcher::baseline_with_budget(&state, space.clone(), scan_budget)
        .await
        .unwrap();
    let mut messages = Vec::new();
    for index in 0..5 {
        messages.push(
            create_chat_message(
                &state,
                "ops",
                &format!("mention @owner {index}"),
                22_001 + index as i64,
            )
            .await,
        );
    }
    let ids: Vec<String> = messages.iter().map(|message| message.id.clone()).collect();
    let baseline_position = Some((baseline.created_at_ms, baseline.id.clone()));

    let first = next_ready(&mut watcher, &state).await;
    assert_eq!(
        mention_ids(&first.chat_mentions),
        vec![ids[4].clone(), ids[3].clone()]
    );
    assert!(first.continuation.is_some(), "{first:?}");
    assert_eq!(
        watcher.chat_baselines.get("ops").cloned(),
        baseline_position
    );

    let (resumed_second, second) = resume_ready(
        &state,
        space.clone(),
        first.continuation.as_deref().unwrap(),
        scan_budget,
    )
    .await;
    assert_eq!(
        mention_ids(&second.chat_mentions),
        vec![ids[2].clone(), ids[1].clone()]
    );
    assert!(second.continuation.is_some(), "{second:?}");
    assert_eq!(
        resumed_second.chat_baselines.get("ops").cloned(),
        baseline_position
    );

    let (resumed_third, third) = resume_ready(
        &state,
        space,
        second.continuation.as_deref().unwrap(),
        scan_budget,
    )
    .await;
    assert_eq!(mention_ids(&third.chat_mentions), vec![ids[0].clone()]);
    assert!(third.continuation.is_none(), "{third:?}");
    let newest = messages.last().unwrap();
    assert_eq!(
        resumed_third.chat_baselines.get("ops").cloned(),
        Some((newest.created_at_ms, newest.id.clone()))
    );
}

#[tokio::test]
async fn continuation_rejects_mismatched_space_and_malformed_or_oversized_cursors() {
    let (state, _home) = watch_state();
    state
        .store
        .create_space(
            CreateSpaceRequest {
                id: SpaceId::new("ops"),
                name: "Operations".into(),
            },
            now_ms(),
        )
        .await
        .unwrap();
    let scan_budget = budget(1, 64, 64 * 1024);
    let ops = Some(SpaceId::new("ops"));
    let mut watcher = AttentionWatcher::baseline_with_budget(&state, ops.clone(), scan_budget)
        .await
        .unwrap();
    let decision = next_ready(&mut watcher, &state).await;
    let continuation = decision.continuation.expect("continuation");

    for wrong_space in [Some(SpaceId::new("general")), None] {
        let error =
            AttentionWatcher::resume_with_budget(&state, wrong_space, &continuation, scan_budget)
                .await
                .err()
                .expect("space mismatch must be rejected");
        assert!(error.contains("space_id"), "{error}");
    }
    for malformed in ["", "watch1:", "watch1:not-base64!", "v0:abc"] {
        let error =
            AttentionWatcher::resume_with_budget(&state, ops.clone(), malformed, scan_budget)
                .await
                .err()
                .expect("malformed continuation must be rejected");
        assert!(error.contains("continuation"), "{error}");
    }
    let oversized = format!("watch1:{}", "A".repeat(70 * 1024));
    let error = AttentionWatcher::resume_with_budget(&state, ops, &oversized, scan_budget)
        .await
        .err()
        .expect("oversized continuation must be rejected");
    assert!(error.contains("size bound"), "{error}");
}
