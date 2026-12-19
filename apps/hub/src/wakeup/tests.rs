use super::*;
use protocol::{ExecutorKind, WorkerInventory};
use std::sync::Arc;
use store::HubStore;

fn test_state() -> (tempfile::TempDir, HubState) {
    let home = tempfile::tempdir().unwrap();
    let config = crate::config::HubConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        home: protocol::MyrletHome::resolve(Some(home.path())).unwrap(),
        shutdown_timeout_ms: 1_000,
        ui_enabled: false,
        archive_retention_days: None,
        webhooks: Vec::new(),
        mcp: Default::default(),
    };
    let state = HubState::new(config, Arc::new(HubStore::open_in_memory().unwrap()));
    (home, state)
}

/// A burst of command notifications leaves only one pending wakeup, so the loop runs
/// one scan for the burst rather than one scan per command.
#[tokio::test(flavor = "current_thread")]
async fn a_burst_of_wakeups_is_coalesced_into_one_signal() {
    let (_home, state) = test_state();
    let mut ticker = tokio::time::interval(Duration::from_secs(3600));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await;

    for _ in 0..16 {
        request_wakeup(&state);
    }
    tokio::time::timeout(Duration::from_secs(1), wait_for_wakeup(&state, &mut ticker))
        .await
        .expect("the burst leaves one pending wakeup signal");

    let extra = tokio::time::timeout(
        Duration::from_millis(100),
        wait_for_wakeup(&state, &mut ticker),
    )
    .await;
    assert!(
        extra.is_err(),
        "the burst coalesces into a single scan signal"
    );
}

fn worker(id: &str) -> SchedulingWorker {
    SchedulingWorker {
        worker_id: WorkerId::new(id).unwrap(),
        inventory: Some(WorkerInventory {
            slots: 1,
            capabilities: Vec::new(),
            executors: vec![ExecutorKind::Process.into()],
            os_family: None,
        }),
    }
}

fn definition() -> TaskDefinition {
    serde_json::from_str(r#"{"title":"t","prompt":"p"}"#).unwrap()
}

fn ids(eligible: &[&SchedulingWorker]) -> Vec<String> {
    eligible.iter().map(|w| w.worker_id.to_string()).collect()
}

/// The exact preferred Worker wins over an executor-kind preference.
#[test]
fn preferred_worker_id_wins_first() {
    let a = worker("00000000000A0000");
    let mut b = worker("00000000000B0000");
    b.inventory = Some(WorkerInventory {
        slots: 1,
        capabilities: Vec::new(),
        executors: vec![ExecutorKind::Claude.into()],
        os_family: None,
    });
    let eligible = [&a, &b];
    let mut def = definition();
    def.routing.preferred_worker_id = Some(WorkerId::new("00000000000B0000").unwrap());
    def.routing.preferred_executor_kind = Some(ExecutorKind::Claude);
    assert_eq!(first_choice(&eligible, &def), 1);
}

/// An executor-kind preference matches reported inventory.
#[test]
fn preferred_executor_kind_matches_reported_inventory() {
    let a = worker("00000000000A0000");
    let mut b = worker("00000000000B0000");
    b.inventory = Some(WorkerInventory {
        slots: 1,
        capabilities: Vec::new(),
        executors: vec![ExecutorKind::Claude.into()],
        os_family: None,
    });
    let eligible = [&a, &b];
    let mut def = definition();
    def.routing.preferred_executor_kind = Some(ExecutorKind::Claude);
    assert_eq!(first_choice(&eligible, &def), 1);
}

/// A named ACP preference matches reported inventory before a broader kind preference.
#[test]
fn preferred_executor_name_matches_reported_inventory() {
    let a = worker("00000000000A0000");
    let mut b = worker("00000000000B0000");
    b.inventory = Some(WorkerInventory {
        slots: 1,
        capabilities: Vec::new(),
        executors: vec![
            ExecutorKind::Acp.into(),
            protocol::ExecutorInventory {
                kind: ExecutorKind::Acp,
                name: Some("opencode".into()),
                models: Vec::new(),
            },
        ],
        os_family: None,
    });
    let eligible = [&a, &b];
    let mut def = definition();
    def.routing.preferred_executor_name = Some("opencode".into());
    def.routing.preferred_executor_kind = Some(ExecutorKind::Claude);
    assert_eq!(first_choice(&eligible, &def), 1);
}

/// Every unmatched preference degrades to the first eligible Worker in ID order.
#[test]
fn unmatched_preferences_fall_back_to_id_order() {
    let a = worker("00000000000A0000");
    let b = worker("00000000000B0000");
    let eligible = [&a, &b];
    assert_eq!(first_choice(&eligible, &definition()), 0);
    let mut def = definition();
    def.routing.preferred_worker_id = Some(WorkerId::new("1111111111110000").unwrap());
    assert_eq!(first_choice(&eligible, &def), 0);
}

/// A manual Task's incompatible `process` preference never promotes a mixed Worker over
/// a Codex-only one: preference is only evaluated against compatible configured kinds.
#[test]
fn an_incompatible_preference_does_not_rank_a_manual_task() {
    let mut a = worker("00000000000A0000");
    a.inventory = Some(WorkerInventory {
        slots: 1,
        capabilities: Vec::new(),
        executors: vec![ExecutorKind::Process.into(), ExecutorKind::Pi.into()],
        os_family: None,
    });
    let b = worker("00000000000B0000");
    let mut manual = definition();
    manual.execution.completion_policy = protocol::CompletionPolicy::Manual;
    manual.routing.preferred_executor_kind = Some(ExecutorKind::Process);
    {
        let eligible = [&a, &b];
        // The raw inventory contains `process`, but the manual preference is ignored, so
        // the first eligible Worker in ID order is chosen.
        assert_eq!(first_choice(&eligible, &manual), 0);
    }
    // With a compatible preference, Pi earns the preference as usual.
    a.inventory = Some(WorkerInventory {
        slots: 1,
        capabilities: Vec::new(),
        executors: vec![ExecutorKind::Pi.into()],
        os_family: None,
    });
    manual.routing.preferred_executor_kind = Some(ExecutorKind::Pi);
    let eligible = [&a, &b];
    assert_eq!(first_choice(&eligible, &manual), 0);
}

/// Later hints continue in ID order and wrap, so a silent preference never blocks work.
#[test]
fn later_hints_rotate_in_id_order_and_wrap() {
    let a = worker("00000000000A0000");
    let b = worker("00000000000B0000");
    let c = worker("00000000000C0000");
    let eligible = [&a, &b, &c];
    assert_eq!(
        ids(&eligible),
        ["00000000000A0000", "00000000000B0000", "00000000000C0000"]
    );
    assert_eq!(next_in_rotation(&eligible, &a.worker_id), Some(1));
    assert_eq!(next_in_rotation(&eligible, &b.worker_id), Some(2));
    assert_eq!(next_in_rotation(&eligible, &c.worker_id), Some(0));
    assert_eq!(next_in_rotation(&[], &a.worker_id), None);
}

/// A named Prompt write neither sets the scoped-change signal nor clears refused pairs;
/// a scoped Prompt write still does both.
#[test]
fn named_prompt_writes_preserve_claim_refusals_and_scoped_writes_clear_them() {
    let (_home, state) = test_state();
    let workers = [worker("00000000000A0000"), worker("00000000000B0000")];
    let task = TaskId::new("0000000000000001").unwrap();
    context_refused(&state, &task, &workers[0].worker_id);
    let mut scheduler = Scheduler::default();
    scheduler.absorb(std::mem::take(&mut *signals(&state)));

    prompt_changed(&state, "review");
    {
        let pending = signals(&state);
        assert!(
            !pending.context_changed,
            "named Prompt set a Context change"
        );
    }
    scheduler.absorb(std::mem::take(&mut *signals(&state)));
    let refs: Vec<&SchedulingWorker> = workers.iter().collect();
    assert_eq!(
        scheduler.tasks[&task]
            .next_worker(&refs, &definition())
            .map(|worker| worker.worker_id.clone()),
        Some(workers[1].worker_id.clone()),
        "named Prompt edit must not re-hint the refused Worker first"
    );

    prompt_changed(&state, "hub");
    assert!(
        signals(&state).context_changed,
        "scoped Prompt signals change"
    );
    scheduler.absorb(std::mem::take(&mut *signals(&state)));
    assert_eq!(
        scheduler.tasks[&task]
            .next_worker(&refs, &definition())
            .map(|worker| worker.worker_id.clone()),
        Some(workers[0].worker_id.clone()),
        "scoped Prompt edit clears the refusal"
    );
    assert_eq!(scheduler.tasks[&task].refused.len(), 0);
}

/// A refused pair is skipped, even as the first choice, until a Context change signal;
/// the change wins over a refusal drained in the same pass.
#[test]
fn a_refused_pair_is_skipped_until_the_context_changes() {
    let workers = [worker("00000000000A0000"), worker("00000000000B0000")];
    let task = TaskId::new("0000000000000001").unwrap();
    let mut scheduler = Scheduler::default();
    let refuse = |refused: bool, changed: bool| WakeupSignals {
        refused: refused
            .then(|| (task.clone(), workers[0].worker_id.clone()))
            .into_iter()
            .collect(),
        context_changed: changed,
        queued_changed: HashSet::new(),
    };
    let chosen = |scheduler: &Scheduler| {
        let refs: Vec<&SchedulingWorker> = workers.iter().collect();
        scheduler.tasks[&task]
            .next_worker(&refs, &definition())
            .map(|worker| worker.worker_id.to_string())
    };

    scheduler.absorb(refuse(true, false));
    assert_eq!(chosen(&scheduler).as_deref(), Some("00000000000B0000"));
    scheduler.absorb(refuse(false, true));
    assert_eq!(chosen(&scheduler).as_deref(), Some("00000000000A0000"));
    scheduler.absorb(refuse(true, true));
    assert_eq!(chosen(&scheduler).as_deref(), Some("00000000000A0000"));
}

/// A Task hinted within the interval is not hinted again; a stale hint rotates on.
#[test]
fn a_recent_hint_is_not_repeated() {
    let workers = [worker("00000000000A0000"), worker("00000000000B0000")];
    let mut hints = TaskHints {
        last: Some((workers[0].worker_id.clone(), Instant::now())),
        ..TaskHints::default()
    };
    let refs: Vec<&SchedulingWorker> = workers.iter().collect();
    assert!(hints.next_worker(&refs, &definition()).is_none());
    hints.last = Some((workers[0].worker_id.clone(), Instant::now() - HINT_INTERVAL));
    assert_eq!(
        hints.next_worker(&refs, &definition()).unwrap().worker_id,
        workers[1].worker_id
    );
}

/// Mid-sweep pages keep every Task's state; a wrap forgets only Tasks the completed
/// sweep did not find queued, including off-page Tasks that left the queue.
#[test]
fn a_wrap_forgets_only_tasks_the_sweep_did_not_find() {
    let first = TaskId::new("0000000000000001").unwrap();
    let second = TaskId::new("0000000000000002").unwrap();
    let cursor = QueuedCursor {
        priority_rank: 1,
        created_at_ms: 1,
        id: first.clone(),
    };
    let mut scheduler = Scheduler::default();
    scheduler.visit([&first]);
    scheduler.advance(Some(cursor.clone()));
    assert_eq!(scheduler.after, Some(cursor));
    scheduler.visit([&second]);
    scheduler.advance(None);
    assert_eq!(scheduler.after, None);
    assert_eq!(
        scheduler.tasks.len(),
        2,
        "both were queued during the sweep"
    );

    // The next sweep finds only the second Task queued.
    scheduler.visit([&second]);
    scheduler.advance(None);
    assert!(!scheduler.tasks.contains_key(&first));
    assert!(scheduler.tasks.contains_key(&second));
}

fn queued_cursor(priority_rank: i64, created_at_ms: i64, id: &str) -> QueuedCursor {
    QueuedCursor {
        priority_rank,
        created_at_ms,
        id: TaskId::new(id).unwrap(),
    }
}

/// Claim order is `priority DESC, created_at_ms ASC, id ASC`: a higher priority or an older
/// Task sorts at or before a cursor, and a newer Task at the same priority sorts after it.
#[test]
fn claim_order_comparison_follows_priority_then_fifo() {
    let normal_at_ten = queued_cursor(1, 10, "0000000000000002");
    assert!(claim_order_at_or_before(
        &queued_cursor(2, 999, "0000000000000009"),
        &normal_at_ten
    ));
    assert!(claim_order_at_or_before(
        &queued_cursor(1, 10, "0000000000000001"),
        &normal_at_ten
    ));
    assert!(claim_order_at_or_before(
        &queued_cursor(1, 10, "0000000000000002"),
        &normal_at_ten
    ));
    assert!(!claim_order_at_or_before(
        &queued_cursor(1, 10, "0000000000000003"),
        &normal_at_ten
    ));
    assert!(!claim_order_at_or_before(
        &queued_cursor(1, 11, "0000000000000001"),
        &normal_at_ten
    ));
    assert!(!claim_order_at_or_before(
        &queued_cursor(0, 1, "0000000000000001"),
        &normal_at_ten
    ));
}

async fn submit_queued(
    state: &HubState,
    key: &str,
    priority: protocol::TaskPriority,
    created_at_ms: i64,
) -> TaskId {
    let mut definition = definition();
    definition.priority = priority;
    state
        .store
        .create_task(
            key.to_string(),
            definition,
            store::access::Coordinator::Admin,
            created_at_ms,
        )
        .await
        .unwrap()
        .0
        .id
}

/// A created or reprioritized queued Task that now sorts at or before the resume cursor
/// rewinds the scan to the head of the claim order; one that sorts after it, or is not
/// queued, leaves the continuation unchanged.
#[tokio::test]
async fn a_changed_queued_task_before_the_cursor_rewinds_the_scan() {
    let (_home, state) = test_state();
    let cursor = queued_cursor(1, 100, "0000000000000002");
    let mut scheduler = Scheduler {
        after: Some(cursor.clone()),
        ..Scheduler::default()
    };

    // A new high-priority Task sorts before a normal cursor.
    let high = submit_queued(&state, "high", protocol::TaskPriority::High, 200).await;
    scheduler
        .rewind_if_reordered(&state, &HashSet::from([high]))
        .await;
    assert_eq!(scheduler.after, None, "a higher-priority Task rewinds");

    // A Task that sorts after the cursor or is not queued keeps the continuation.
    scheduler.after = Some(cursor.clone());
    let late_normal =
        submit_queued(&state, "late-normal", protocol::TaskPriority::Normal, 300).await;
    let low = submit_queued(&state, "low", protocol::TaskPriority::Low, 1).await;
    let missing = TaskId::new("0000000000000009").unwrap();
    scheduler
        .rewind_if_reordered(&state, &HashSet::from([late_normal, low, missing]))
        .await;
    assert_eq!(scheduler.after, Some(cursor));

    // No resume cursor means there is nothing to rewind.
    scheduler.after = None;
    let older_normal =
        submit_queued(&state, "older-normal", protocol::TaskPriority::Normal, 50).await;
    scheduler
        .rewind_if_reordered(&state, &HashSet::from([older_normal]))
        .await;
    assert_eq!(scheduler.after, None);
}
