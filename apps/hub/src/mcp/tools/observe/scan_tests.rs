use std::collections::HashSet;

use protocol::{
    SpaceId, WatchChatMention, WatchDecision, MAX_INBOX_LIMIT, MAX_SPACE_MESSAGE_LIMIT,
};

use super::{deadline_stops_scan, AttentionStep, AttentionWatcher};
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
    use store::access::Coordinator;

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
