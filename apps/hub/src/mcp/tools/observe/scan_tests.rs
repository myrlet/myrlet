use std::collections::HashSet;

use protocol::{
    ClaimTaskRequest, CreateSpaceMessageRequest, CreateSpaceRequest, InboxCursor, LifecycleEvent,
    LifecycleReport, SpaceId, SpaceMessage, TaskId, TaskStatus, UpdateMessageRequest,
    WatchChatMention, WatchDecision, WatchInboxMessage, WatchTerminal, WatchWorkerEventKind,
    WorkerId, MAX_INBOX_LIMIT, MAX_SPACE_MESSAGE_LIMIT,
};
use store::access::Coordinator;
use store::chat::SpaceMessagePreparation;

use super::budget::serialized_match_bytes;
use super::source::Scan;
use super::{deadline_stops_scan, AttentionStep, AttentionWatcher, ScanBudget};
use crate::state::{now_ms, HubState, LiveWorker, Outbound};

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

#[tokio::test]
async fn resumed_global_scan_reconciles_new_spaces_without_rescanning_existing_spaces() {
    let (state, _home) = watch_state();
    state
        .store
        .create_space(
            CreateSpaceRequest {
                id: SpaceId::new("zeta"),
                name: "Zeta".into(),
            },
            now_ms(),
        )
        .await
        .unwrap();
    create_chat_message(&state, "general", "baseline general", 30_000).await;
    create_chat_message(&state, "zeta", "baseline zeta", 30_000).await;
    let scan_budget = budget(2, 64, 64 * 1024);
    let mut watcher = AttentionWatcher::baseline_with_budget(&state, None, scan_budget)
        .await
        .unwrap();
    let general = create_chat_message(&state, "general", "new @owner general", 30_001).await;
    let zeta = create_chat_message(&state, "zeta", "new @owner zeta", 30_001).await;

    let first = next_ready(&mut watcher, &state).await;
    assert_eq!(mention_ids(&first.chat_mentions), vec![general.id.clone()]);
    let continuation = first
        .continuation
        .expect("the first page budget must stop after general");

    state
        .store
        .create_space(
            CreateSpaceRequest {
                id: SpaceId::new("aaa"),
                name: "AAA".into(),
            },
            now_ms(),
        )
        .await
        .unwrap();
    let aaa = create_chat_message(&state, "aaa", "new @owner aaa", 30_001).await;

    let (_resumed, second) = resume_ready(&state, None, &continuation, scan_budget).await;
    assert_eq!(
        mention_ids(&second.chat_mentions),
        vec![zeta.id, aaa.id],
        "resume must scan the existing tail and the newly created Space once"
    );
    assert!(second.continuation.is_none(), "{second:?}");
}

#[tokio::test]
async fn continuation_keeps_failed_and_worker_deltas_within_the_match_budget() {
    let (state, _home) = watch_state();
    let seed = attention_seed(&state).await;
    let _connection = connect_worker(&state, &seed.worker_id, "watch-conn");
    let page_budget = budget(1, 64, 64 * 1024);
    let mut watcher = AttentionWatcher::baseline_with_budget(&state, None, page_budget)
        .await
        .unwrap();
    let first = next_ready(&mut watcher, &state).await;
    let continuation = first
        .continuation
        .expect("page exhaustion must produce a continuation");

    let base = now_ms();
    let failed_a = fail_task(&state, &seed, "failed-a", 2, base).await;
    let failed_b = fail_task(&state, &seed, "failed-b", 3, base + 10).await;
    let terminal = WatchTerminal::task(failed_a.to_string(), TaskStatus::Failed);
    let byte_budget = budget(8, 64, serialized_match_bytes(&terminal).unwrap() + 1);
    let (_, partial) = resume_ready(&state, None, &continuation, byte_budget).await;
    assert_eq!(terminal_ids(&partial), vec![failed_a.to_string()]);
    let (_, rest) = resume_ready(&state, None, &partial.continuation.unwrap(), byte_budget).await;
    assert_eq!(terminal_ids(&rest), vec![failed_b.to_string()]);

    state.unregister_connection(&seed.worker_id, "watch-conn");
    let match_budget = budget(8, 1, 64 * 1024);

    let (_second_watcher, second) = resume_ready(&state, None, &continuation, match_budget).await;
    assert_eq!(terminal_ids(&second), vec![failed_a.to_string()]);
    assert!(second.workers.is_empty(), "{second:?}");
    let continuation = second
        .continuation
        .expect("one terminal must exhaust the match budget");

    let third_task = fail_task(&state, &seed, "failed-c", 4, base + 20).await;
    let (_third_watcher, third) = resume_ready(&state, None, &continuation, match_budget).await;
    assert_eq!(terminal_ids(&third), vec![failed_b.to_string()]);
    assert!(third.workers.is_empty(), "{third:?}");
    let continuation = third
        .continuation
        .expect("pending terminal and Worker signals remain");

    let (_fourth_watcher, fourth) = resume_ready(&state, None, &continuation, match_budget).await;
    assert_eq!(terminal_ids(&fourth), vec![third_task.to_string()]);
    assert!(fourth.workers.is_empty(), "{fourth:?}");
    let continuation = fourth
        .continuation
        .expect("the pending Worker signal remains");

    let (_fifth_watcher, fifth) = resume_ready(&state, None, &continuation, match_budget).await;
    assert!(fifth.terminal.is_empty(), "{fifth:?}");
    assert_eq!(fifth.workers.len(), 1, "{fifth:?}");
    assert_eq!(fifth.workers[0].worker_id, seed.worker_id);
    assert_eq!(fifth.workers[0].event, WatchWorkerEventKind::Offline);
    let continuation = fifth
        .continuation
        .expect("the scan still has unvisited pages");

    let mut finished =
        AttentionWatcher::resume_with_budget(&state, None, &continuation, match_budget)
            .await
            .unwrap();
    assert!(matches!(
        finished.step(&state).await.unwrap(),
        AttentionStep::Idle
    ));
}

#[tokio::test]
async fn failed_watermark_keeps_continuation_bounded_and_resumes_without_replaying_history() {
    let (state, _home) = watch_state();
    let seed = attention_seed(&state).await;
    // 3000 failed Task IDs alone overflow the old full-set cursor (>64 KiB once base64
    // encoded), and retained Worker history used to grow the Worker baseline linearly.
    state
        .store
        .execute_test_sql(
            "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 3000)
             INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, status,
                                created_at_ms, updated_at_ms, terminal_at_ms, archived_at_ms)
             SELECT printf('%016d', n), printf('%016d', n), 1, 'general',
                    'historical failure', '{}', 'failed', 1, 1, 1000 + n,
                    CASE WHEN n <= 1000 THEN 1 END
             FROM seq;
             INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, status,
                                created_at_ms, updated_at_ms, terminal_at_ms)
             VALUES ('9999999999999999', '9999999999999999', 1, 'general',
                     'legacy failure', '{}', 'failed', 1, 1, NULL);
             WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 1000)
             INSERT INTO workers (worker_id, token_sha256, revoked, approval, permission_tier,
                                  draining, created_at_ms)
             SELECT printf('%016d', 100000 + n), printf('historical-%d', n), n <= 500, 'approved', 'worker',
                    0, 1
             FROM seq;
             INSERT INTO workers (worker_id, token_sha256, revoked, approval, permission_tier,
                                  draining, created_at_ms)
             VALUES ('000000000000000B', 'pending-worker', 0, 'pending', 'worker', 0, 1);"
                .to_owned(),
        )
        .await
        .unwrap();

    let page_budget = budget(1, 64, 64 * 1024);
    let mut watcher = AttentionWatcher::baseline_with_budget(&state, None, page_budget)
        .await
        .unwrap();
    let first = next_ready(&mut watcher, &state).await;
    assert!(terminal_ids(&first).is_empty(), "{first:?}");
    assert!(first.workers.is_empty(), "{first:?}");
    let continuation = first
        .continuation
        .expect("page exhaustion must return a continuation with historical failures");
    assert!(
        continuation.len() < 8 * 1024,
        "continuation grew with retained history: {} bytes",
        continuation.len()
    );

    let base = now_ms().max(10_000);
    let failed_a = fail_task(&state, &seed, "watermark-a", 2, base).await;
    let failed_b = fail_task(&state, &seed, "watermark-b", 3, base + 10).await;
    let match_budget = budget(8, 1, 64 * 1024);

    let (_second_watcher, second) = resume_ready(&state, None, &continuation, match_budget).await;
    assert_eq!(
        terminal_ids(&second),
        vec![failed_a.to_string()],
        "{second:?}"
    );
    assert!(second.workers.is_empty(), "{second:?}");
    let continuation = second
        .continuation
        .expect("a budget-stopped scan must return its match plus a continuation");
    assert!(continuation.len() < 8 * 1024);

    let (_third_watcher, third) = resume_ready(&state, None, &continuation, match_budget).await;
    assert_eq!(
        terminal_ids(&third),
        vec![failed_b.to_string()],
        "{third:?}"
    );
    assert!(third.workers.is_empty(), "{third:?}");
    let continuation = third
        .continuation
        .expect("the unvisited Space still needs a page");

    let mut drained =
        AttentionWatcher::resume_with_budget(&state, None, &continuation, ScanBudget::default())
            .await
            .unwrap();
    assert!(matches!(
        drained.step(&state).await.unwrap(),
        AttentionStep::Idle
    ));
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

fn message_ids(messages: &[WatchInboxMessage]) -> Vec<String> {
    messages.iter().map(|message| message.id.clone()).collect()
}

fn mention_ids(mentions: &[WatchChatMention]) -> Vec<String> {
    mentions.iter().map(|mention| mention.id.clone()).collect()
}

fn terminal_ids(decision: &WatchDecision) -> Vec<String> {
    decision
        .terminal
        .iter()
        .map(|terminal| terminal.id.clone())
        .collect()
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

struct AttentionSeed {
    caller: Coordinator,
    worker_id: WorkerId,
    task_id: protocol::TaskId,
}

async fn attention_seed(state: &HubState) -> AttentionSeed {
    use protocol::{ClaimTaskRequest, WorkerInventory};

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
        "slots": 4,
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
    let caller = Coordinator::worker(paired.worker_id.clone(), &paired.credential);
    AttentionSeed {
        caller,
        worker_id: paired.worker_id,
        task_id,
    }
}

fn connect_worker(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
) -> tokio::sync::mpsc::Receiver<Outbound> {
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    assert!(state.install_connection(
        worker_id.clone(),
        LiveWorker {
            connection_id: connection_id.into(),
            tx,
        },
    ));
    rx
}

async fn fail_task(
    state: &HubState,
    seed: &AttentionSeed,
    key: &str,
    slot: u32,
    now_ms: i64,
) -> TaskId {
    let definition = serde_json::from_value(serde_json::json!({
        "title": key,
        "prompt": "trigger failure",
    }))
    .unwrap();
    let task = state
        .store
        .create_task(
            format!("failed-{key}"),
            definition,
            Coordinator::admin(),
            now_ms,
        )
        .await
        .unwrap()
        .0;
    state
        .store
        .claim_task(
            seed.worker_id.clone(),
            ClaimTaskRequest {
                task_id: task.id.clone(),
                slot_id: format!("slot-{slot}").into(),
                executor_kind: None,
                capabilities: Vec::new(),
            },
            now_ms,
        )
        .await
        .unwrap();
    state
        .store
        .report_lifecycle(
            seed.worker_id.clone(),
            task.id.clone(),
            LifecycleReport {
                seq: 1,
                observed_at_ms: now_ms + 1,
                event: LifecycleEvent::Terminated {
                    diagnostic: "test failure".into(),
                },
            },
            now_ms + 1,
        )
        .await
        .unwrap();
    task.id
}

async fn append_attention_inbox(
    state: &HubState,
    seed: &AttentionSeed,
    key: &str,
    markdown: &str,
    created_at_ms: i64,
) -> String {
    let (message, _, _) = state
        .store
        .inbox_create(
            key.to_owned(),
            seed.caller.clone(),
            protocol::CreateMessageRequest {
                markdown: markdown.to_owned(),
                task_id: seed.task_id.clone(),
                decision: None,
            },
            created_at_ms,
        )
        .await
        .unwrap();
    message.id
}

async fn seed_attention_inbox(state: &HubState, count: usize) -> Vec<String> {
    let seed = attention_seed(state).await;
    let mut ids = Vec::with_capacity(count);
    for index in 0..count {
        ids.push(
            append_attention_inbox(
                state,
                &seed,
                &format!("attention-inbox-{index}"),
                &format!("note {index}"),
                10_000 + index as i64,
            )
            .await,
        );
    }
    ids
}

async fn scan_with_prior_matches(
    state: &HubState,
    space: Option<SpaceId>,
    item_bytes: usize,
) -> (Scan, ScanBudget) {
    let mut scan = Scan {
        spaces: super::tracked_spaces(state, space.as_ref()).await.unwrap(),
        ..Scan::default()
    };
    let terminal = WatchTerminal::task("ABCDEFGHJKMNPQRS".into(), TaskStatus::Failed);
    let terminal_bytes = serialized_match_bytes(&terminal).unwrap();
    let mut prior_bytes = 0;
    let build_budget = ScanBudget::default();
    while prior_bytes <= item_bytes {
        assert!(scan
            .push_terminal(terminal.clone(), &build_budget)
            .unwrap()
            .is_none());
        prior_bytes += terminal_bytes;
    }
    (scan, budget(8, 64, prior_bytes + item_bytes - 1))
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
async fn page_one_inbox_exhaustion_clears_unvisited_newest_and_resumes_newer_messages_once() {
    let (state, _home) = watch_state();
    let mut watcher = AttentionWatcher::baseline_with_budget(&state, None, ScanBudget::default())
        .await
        .unwrap();
    let seed = attention_seed(&state).await;
    let first_id =
        append_attention_inbox(&state, &seed, "attention-inbox-0", "note 0", 10_000).await;
    let page = state
        .store
        .inbox_list(Coordinator::admin(), MAX_INBOX_LIMIT, None)
        .await
        .unwrap();
    let first_message = page
        .messages
        .into_iter()
        .find(|message| message.id == first_id)
        .unwrap();
    let first_bytes = serialized_match_bytes(&WatchInboxMessage::from(first_message)).unwrap();

    let (scan, scan_budget) = scan_with_prior_matches(&state, None, first_bytes).await;
    watcher.budget = scan_budget;
    watcher.scan = Some(scan);

    let first = next_ready(&mut watcher, &state).await;
    assert!(first.messages.is_empty(), "{first:?}");
    assert!(first.inbox_cursor.is_none(), "{first:?}");
    assert!(first.continuation.is_some(), "{first:?}");
    assert!(watcher.inbox_baseline.is_none());
    let continuation = first
        .continuation
        .expect("page-one first-item exhaustion must continue");

    let newer_id =
        append_attention_inbox(&state, &seed, "attention-inbox-1", "note newer", 10_001).await;
    let (mut resumed, resumed_decision) =
        resume_ready(&state, None, &continuation, scan_budget).await;
    assert_eq!(
        message_ids(&resumed_decision.messages),
        vec![newer_id.clone(), first_id]
    );
    assert!(
        resumed_decision.continuation.is_none(),
        "{resumed_decision:?}"
    );
    let cursor = InboxCursor::decode(resumed_decision.inbox_cursor.as_deref().unwrap()).unwrap();
    assert_eq!(cursor.id, newer_id);
    assert_eq!(resumed.inbox_baseline, Some((10_001, newer_id.clone())));
    assert!(matches!(
        resumed.step(&state).await.unwrap(),
        AttentionStep::Idle
    ));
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
async fn page_one_chat_exhaustion_clears_unvisited_newest_and_resumes_newer_mentions_once() {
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
    let space = Some(SpaceId::new("ops"));
    let mut watcher =
        AttentionWatcher::baseline_with_budget(&state, space.clone(), ScanBudget::default())
            .await
            .unwrap();
    let baseline_position = Some((baseline.created_at_ms, baseline.id.clone()));
    assert_eq!(
        watcher.chat_baselines.get("ops").cloned(),
        baseline_position
    );

    let first = create_chat_message(&state, "ops", "please check @owner", 22_001).await;
    let first_bytes = serialized_match_bytes(&WatchChatMention::from(first.clone())).unwrap();
    let (scan, scan_budget) = scan_with_prior_matches(&state, space.clone(), first_bytes).await;
    watcher.budget = scan_budget;
    watcher.scan = Some(scan);

    let first_decision = next_ready(&mut watcher, &state).await;
    assert!(
        first_decision.chat_mentions.is_empty(),
        "{first_decision:?}"
    );
    assert!(first_decision.continuation.is_some(), "{first_decision:?}");
    assert_eq!(
        watcher.chat_baselines.get("ops").cloned(),
        baseline_position
    );
    let continuation = first_decision
        .continuation
        .expect("page-one first-item exhaustion must continue");

    let newer = create_chat_message(&state, "ops", "newer @owner ping", 22_002).await;
    let (mut resumed, resumed_decision) =
        resume_ready(&state, space, &continuation, scan_budget).await;
    assert_eq!(
        mention_ids(&resumed_decision.chat_mentions),
        vec![newer.id.clone(), first.id]
    );
    assert!(
        resumed_decision.continuation.is_none(),
        "{resumed_decision:?}"
    );
    assert_eq!(
        resumed.chat_baselines.get("ops").cloned(),
        Some((newer.created_at_ms, newer.id.clone()))
    );
    assert!(matches!(
        resumed.step(&state).await.unwrap(),
        AttentionStep::Idle
    ));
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
