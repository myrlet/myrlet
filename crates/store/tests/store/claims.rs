//! Claims, slots, capability gating, and eligibility diagnostics.

use crate::support::*;

#[tokio::test]
async fn a_claim_commits_once_and_racing_claims_yield_one_winner() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = submit(&store, "c", definition("one winner")).await;
    let (first, event) = store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap();
    assert_eq!(
        store.get_task(first.task_id.clone()).await.unwrap().status,
        TaskStatus::Starting
    );
    assert_eq!(
        store
            .get_task(first.task_id.clone())
            .await
            .unwrap()
            .claimed_worker_id,
        Some(worker())
    );
    assert_eq!(first.slot_id.as_str(), SLOT);
    assert_eq!(first.executor_kind, protocol::ExecutorKind::Claude);
    assert_eq!(
        store
            .get_task(first.task_id.clone())
            .await
            .unwrap()
            .claimed_at_ms,
        Some(T0)
    );
    assert_eq!(event.unwrap().kind, "task.lifecycle");

    // The winning Worker replaying its own claim recovers the same Task: a lost
    // acknowledgement never produces a replacement event or a second claim.
    let (recovered, replayed_event) = store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap();
    assert!(replayed_event.is_none(), "a replay commits nothing new");
    assert_eq!(recovered.task_id, first.task_id);

    // A different Worker still loses the race.
    let issued = store
        .create_enrollment_code(Some(600), Some(other()), false, T0)
        .await
        .unwrap();
    store
        .redeem_pairing_code(pair_request_for(issued.enrollment_code, OTHER), T0)
        .await
        .unwrap();
    store
        .record_inventory(other(), inventory(&["shell"], 1), T0)
        .await
        .unwrap();
    store.approve_worker(other(), T0).await.unwrap();
    let second = store.claim_task(other(), claim(&record.id), T0).await;
    assert!(matches!(second, Err(StoreError::AlreadyClaimed)));
    let detail = store.get_task(record.id).await.unwrap();
    assert_eq!(detail.status, TaskStatus::Starting);
    assert_eq!(
        detail.claimed_worker_id,
        Some(worker()),
        "one Task has exactly one claim"
    );
}

/// A Slot runs one Task: an active claim makes the Slot busy, so a second Task on the same
/// `(worker, slot)` is refused while the first claim is retained. Releasing the first claim
/// frees the Slot without weakening the per-Task single claim.
#[tokio::test]
async fn a_busy_slot_refuses_a_second_task_and_release_frees_it() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    // Report two Slots so `slot-2` is a valid range check for the later assertion below.
    store
        .record_inventory(worker(), inventory(&["shell"], 2), T0)
        .await
        .unwrap();

    let first = submit(&store, "first", definition("first on slot-1")).await;
    let second = submit(&store, "second", definition("second on slot-1")).await;

    let (claimed_first, first_event) = store
        .claim_task(worker(), claim(&first.id), T0)
        .await
        .unwrap();
    assert_eq!(
        store
            .get_task(claimed_first.task_id.clone())
            .await
            .unwrap()
            .status,
        TaskStatus::Starting
    );
    assert_eq!(claimed_first.slot_id.as_str(), SLOT);
    assert!(first_event.is_some());

    // The first Task still holds `slot-1`, so the Slot is busy at the Hub.
    let busy = store.claim_task(worker(), claim(&second.id), T0).await;
    assert!(
        matches!(busy, Err(StoreError::SlotOccupied)),
        "one Slot runs one Task: {busy:?}"
    );

    // Each Task still has exactly one committed claim: a replay on the same Slot returns the
    // committed Task without a new claim, and the same Task cannot be recovered through a
    // different Slot.
    let (replayed, replayed_event) = store
        .claim_task(worker(), claim(&first.id), T0)
        .await
        .unwrap();
    assert_eq!(replayed.task_id, first.id);
    assert!(replayed_event.is_none(), "a replay commits nothing new");
    let other_slot = store
        .claim_task(worker(), claim_slot(&first.id, "slot-2"), T0)
        .await;
    assert!(matches!(other_slot, Err(StoreError::AlreadyClaimed)));

    // Releasing the first claim (proven Finish with no open Round) frees the Slot.
    store
        .report_lifecycle(worker(), first.id.clone(), finish_at(1, T0 + 1), T0 + 1)
        .await
        .unwrap();
    let (claimed_second, second_event) = store
        .claim_task(worker(), claim(&second.id), T0)
        .await
        .expect("a released claim frees the Slot");
    assert_eq!(
        store
            .get_task(claimed_second.task_id.clone())
            .await
            .unwrap()
            .status,
        TaskStatus::Starting
    );
    assert_eq!(claimed_second.slot_id.as_str(), SLOT);
    assert!(second_event.is_some());
    assert_ne!(claimed_first.task_id, claimed_second.task_id);
}

/// The one-permit writer is reached on a multi-thread runtime too: overlapping claims and
/// reports serialize instead of interleaving. A spawned "race" with one permit demonstrates
/// serialization, not an ordering guarantee, so this asserts only the promised outcome.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multi_thread_store_calls_serialize_overlapping_claims_and_progress() {
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let _ = enrolled(&store).await;
    let (second, _) = enrolled_other(&store).await;
    store
        .record_inventory(second.clone(), inventory(&["shell"], 1), T0)
        .await
        .unwrap();
    store.approve_worker(second.clone(), T0).await.unwrap();
    let record = submit(&store, "serialized", definition("serialized")).await;

    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let mut claims = Vec::new();
    for claimant in [worker(), second.clone()] {
        let store = Arc::clone(&store);
        let barrier = Arc::clone(&barrier);
        let request = claim(&record.id);
        claims.push(tokio::spawn(async move {
            barrier.wait().await;
            store.claim_task(claimant, request, T0).await
        }));
    }
    let first = claims.remove(0).await.unwrap();
    let second_claim = claims.remove(0).await.unwrap();
    let winners = [first, second_claim]
        .into_iter()
        .filter(Result::is_ok)
        .count();
    assert_eq!(winners, 1, "exactly one concurrent claim commits");
    let claimed = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(claimed.status, TaskStatus::Starting);
    let winner = claimed
        .claimed_worker_id
        .clone()
        .expect("one Worker owns the committed claim");
    // The winner must open its Round before Progress can be stored against it.
    store
        .report_lifecycle(winner.clone(), record.id.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    assert!(
        winner == worker() || winner == second,
        "the winner is one of the two racing Workers"
    );

    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let mut reports = Vec::new();
    for (observed_at_ms, title) in [(10, "older"), (20, "newer")] {
        let store = Arc::clone(&store);
        let barrier = Arc::clone(&barrier);
        let task_id = record.id.clone();
        let winner = winner.clone();
        reports.push(tokio::spawn(async move {
            barrier.wait().await;
            store
                .record_progress(winner, task_id, progress(observed_at_ms, title), T0)
                .await
        }));
    }
    let first = reports.remove(0).await.unwrap();
    let second_report = reports.remove(0).await.unwrap();
    assert!(
        first.is_ok() || second_report.is_ok(),
        "at least one overlapping report commits"
    );
    for result in [first, second_report] {
        if let Err(error) = result {
            assert!(
                matches!(error, StoreError::StaleWrite),
                "an older overlapping report is fenced by the stored watermark: {error:?}"
            );
        }
    }
    let round = store.task_round(record.id, 1).await.unwrap();
    let progress = round.progress.expect("the Progress report was stored");
    assert_eq!(progress.len(), 1);
    assert_eq!(
        progress[0].title, "newer",
        "the later observation wins regardless of execution order"
    );
}

/// A claim and a cancellation compete for the same Task through the single writer. If the
/// claim commits first, cancellation retains that protective claim until Finish; if
/// cancellation commits first, the claim observes the terminal Task and cannot recreate
/// execution authority. The outcome may vary by scheduling, but both orders have exactly one
/// valid durable state.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_claim_and_cancel_linearize_to_one_durable_outcome() {
    for iteration in 0..8 {
        let store = Arc::new(HubStore::open_in_memory().unwrap());
        let _ = enrolled(&store).await;
        let record = submit(
            &store,
            &format!("claim-cancel-{iteration}"),
            definition("claim and cancel"),
        )
        .await;
        let barrier = Arc::new(tokio::sync::Barrier::new(2));

        let claim_store = Arc::clone(&store);
        let claim_barrier = Arc::clone(&barrier);
        let claim_task_id = record.id.clone();
        let claim_job = tokio::spawn(async move {
            claim_barrier.wait().await;
            claim_store
                .claim_task(worker(), claim(&claim_task_id), T0)
                .await
        });

        let cancel_store = Arc::clone(&store);
        let cancel_task_id = record.id.clone();
        let cancel_job = tokio::spawn(async move {
            barrier.wait().await;
            cancel_store
                .cancel_task(
                    "claim-cancel".into(),
                    cancel_task_id,
                    cancel_request(),
                    Coordinator::admin(),
                    T0,
                )
                .await
        });

        let claim_outcome = claim_job.await.unwrap();
        let cancel_outcome = cancel_job.await.unwrap();
        let (claim_won, cancellation) = match (claim_outcome, cancel_outcome) {
            (Ok((claimed, _)), Ok(cancellation)) => {
                assert_eq!(claimed.task_id, record.id);
                (true, cancellation)
            }
            (Err(StoreError::InvalidTransition), Ok(cancellation)) => (false, cancellation),
            (claim, cancel) => {
                panic!("claim and cancel must linearize: claim={claim:?}, cancel={cancel:?}")
            }
        };
        let (receipt, cancel_target, event, replay) = cancellation;
        assert_eq!(receipt.status, TaskStatus::Cancelled);
        assert!(!replay);
        assert!(event.is_some());
        assert_eq!(cancel_target.is_some(), claim_won);
        if claim_won {
            assert_eq!(cancel_target, Some(worker()));
        }

        let detail = store.get_task(record.id.clone()).await.unwrap();
        assert_eq!(detail.status, TaskStatus::Cancelled);
        assert_eq!(detail.claimed_worker_id.is_some(), claim_won);
        assert_eq!(
            detail.claim_released_at_ms, None,
            "cancellation never proves termination or frees a claim"
        );

        let replay = store.claim_task(worker(), claim(&record.id), T0 + 1).await;
        if claim_won {
            let (replayed, event) = replay.unwrap();
            assert_eq!(replayed.task_id, record.id);
            assert!(event.is_none());
        } else {
            assert!(matches!(replay, Err(StoreError::InvalidTransition)));
        }
    }
}

#[tokio::test]
async fn claim_requires_slot_range_and_a_configured_executor_kind() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;

    // Only `slot-1` exists on a one-Slot Worker; out-of-range or malformed IDs conflict.
    let record = submit(&store, "slot", definition("slot conflicts")).await;
    for bad in ["slot-2", "slot-a", "slot-0"] {
        let refused = store
            .claim_task(worker(), claim_slot(&record.id, bad), T0)
            .await;
        assert!(
            matches!(refused, Err(StoreError::InvalidTransition)),
            "{bad} must not be claimable"
        );
    }

    // An Executor kind the Worker does not report is likewise a conflict.
    let absent = ClaimTaskRequest {
        task_id: record.id.clone(),
        slot_id: SLOT.into(),
        executor_kind: Some(protocol::ExecutorKind::Codex),
        capabilities: Vec::new(),
    };
    let refused = store.claim_task(worker(), absent, T0).await;
    assert!(matches!(refused, Err(StoreError::InvalidTransition)));
    assert_eq!(
        store.get_task(record.id).await.unwrap().status,
        TaskStatus::Queued,
        "an ineligible claim leaves the Task queued"
    );
}

#[tokio::test]
async fn held_tasks_and_cancelled_tasks_cannot_be_claimed() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let root = submit(&store, "root", definition("root")).await;
    let prerequisite = submit(&store, "a", child("a", &root.id)).await;
    let mut blocked_definition = child("b", &root.id);
    blocked_definition.dependencies = vec![protocol::Dependency::finished(prerequisite.id.clone())];
    let blocked = submit(&store, "b", blocked_definition).await;
    let held = store.claim_task(worker(), claim(&blocked.id), T0).await;
    assert!(matches!(held, Err(StoreError::InvalidTransition)));

    store
        .cancel_task(
            "c".into(),
            prerequisite.id.clone(),
            cancel_request(),
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    let cancelled = store
        .claim_task(worker(), claim(&prerequisite.id), T0)
        .await;
    assert!(matches!(cancelled, Err(StoreError::InvalidTransition)));
}

#[tokio::test]
async fn eligibility_diagnostics_explain_why_a_queued_task_is_unclaimed() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = submit(&store, "diag", definition("diagnosed")).await;

    // The online, capable Worker count reflects the live connection map.
    let online: HashSet<WorkerId> = [worker()].into_iter().collect();
    let eased = store
        .task_eligibility_diagnostics(record.id.clone(), online.clone(), T0)
        .await
        .unwrap();
    assert!(eased.claimable);
    assert_eq!(eased.diagnostics.online_eligible_worker_count, 1);
    assert!(eased.diagnostics.missing_capabilities.is_empty());
    assert_eq!(eased.diagnostics.queued_for_ms, Some(0));
    // No soft preference is set, so the executor preference hint is absent.
    assert_eq!(
        eased.diagnostics.worker_with_preferred_executor_kind_online,
        None
    );

    // No Worker connected: nothing can claim it.
    let lonely = store
        .task_eligibility_diagnostics(record.id.clone(), HashSet::new(), T0 + 5_000)
        .await
        .unwrap();
    assert_eq!(lonely.diagnostics.online_eligible_worker_count, 0);
    assert_eq!(lonely.diagnostics.queued_for_ms, Some(5_000));

    // A soft preference reports whether an eligible Worker matches it.
    let mut preferred = definition("preferred");
    preferred.routing.preferred_executor_kind = Some(protocol::ExecutorKind::Claude);
    let with_pref = store
        .create_task(
            "pref".into(),
            preferred,
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap()
        .0;
    let hinted = store
        .task_eligibility_diagnostics(with_pref.id.clone(), online, T0)
        .await
        .unwrap();
    assert_eq!(
        hinted
            .diagnostics
            .worker_with_preferred_executor_kind_online,
        Some(true),
        "the enrolled Worker reports the claude kind"
    );
}

#[tokio::test]
async fn eligibility_counts_configured_slots_even_with_an_active_claim() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let active = submit(&store, "active", definition("active")).await;
    store
        .claim_task(worker(), claim(&active.id), T0)
        .await
        .unwrap();
    let waiting = submit(&store, "waiting", definition("waiting")).await;

    let online: HashSet<WorkerId> = [worker()].into_iter().collect();
    let eligibility = store
        .task_eligibility_diagnostics(waiting.id.clone(), online, T0)
        .await
        .unwrap();
    assert_eq!(
        eligibility.diagnostics.online_eligible_worker_count, 1,
        "the documented predicate is configured slots > 0, not live free capacity"
    );
}

/// Two Workers each satisfy one of two required capabilities but neither satisfies both;
/// diagnostics must report both capabilities as covered while no single Worker is eligible.
#[tokio::test]
async fn eligibility_diagnostics_cover_split_capabilities_without_a_full_match() {
    let store = HubStore::open_in_memory().unwrap();
    for name in ["rust", "docker"] {
        let request: protocol::CreateCapabilityRequest = serde_json::from_value(
            serde_json::json!({ "name": name, "description": "test capability" }),
        )
        .unwrap();
        store.add_capability(request, T0).await.unwrap();
    }

    // Worker A reports `rust`, Worker B reports `docker`.
    async fn enroll(store: &HubStore, id: &str, capability: &str) {
        let issued = store
            .create_enrollment_code(Some(600), None, false, T0)
            .await
            .unwrap();
        let request: protocol::PairWorkerRequest = serde_json::from_value(serde_json::json!({
            "enrollmentCode": issued.enrollment_code,
            "workerId": id,
        }))
        .unwrap();
        store.redeem_pairing_code(request, T0).await.unwrap();
        let inv: WorkerInventory = serde_json::from_value(serde_json::json!({
            "slots": 1,
            "capabilities": [capability],
            "executors": [{"kind": "claude", "models": []}],
        }))
        .unwrap();
        store
            .record_inventory(WorkerId::new(id).unwrap(), inv, T0)
            .await
            .unwrap();
        store
            .approve_worker(WorkerId::new(id).unwrap(), T0)
            .await
            .unwrap();
    }
    enroll(&store, "00000000000A0000", "rust").await;
    enroll(&store, "00000000000B0000", "docker").await;

    let mut task = definition("needs both");
    task.routing.required_capabilities = vec!["rust".into(), "docker".into()];
    let record = store
        .create_task(
            "split".into(),
            task,
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap()
        .0;

    let online: HashSet<WorkerId> = [
        WorkerId::new("00000000000A0000").unwrap(),
        WorkerId::new("00000000000B0000").unwrap(),
    ]
    .into_iter()
    .collect();
    let eligibility = store
        .task_eligibility_diagnostics(record.id.clone(), online, T0)
        .await
        .unwrap();
    assert!(
        eligibility.diagnostics.missing_capabilities.is_empty(),
        "both capabilities are covered by online Workers: {:?}",
        eligibility.diagnostics.missing_capabilities
    );
    assert_eq!(
        eligibility.diagnostics.online_eligible_worker_count, 0,
        "no single Worker satisfies both required capabilities"
    );
}

/// Manual completion filters the configured Executor kinds before any preference, so a
/// `process`-only Worker is ineligible, a mixed Worker is eligible through its interactive
/// kind, and an incompatible explicit claim never commits.
#[tokio::test]
async fn manual_completion_requires_a_compatible_executor_kind() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = enrolled(&store).await;

    let process_only: WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": [],
        "executors": [{"kind": "process", "models": []}],
    }))
    .unwrap();
    store
        .record_inventory(worker_id.clone(), process_only, T0)
        .await
        .unwrap();
    store.approve_worker(worker_id.clone(), T0).await.unwrap();

    let manual = submit(&store, "manual", manual_definition("manual")).await;
    let approval = store
        .claim_task(worker_id.clone(), claim(&manual.id), T0)
        .await
        .unwrap_err();
    assert!(
        matches!(approval, StoreError::InvalidTransition),
        "a process-only Worker cannot claim a manual Task: {approval:?}"
    );
    assert_eq!(
        store.get_task(manual.id.clone()).await.unwrap().status,
        TaskStatus::Queued
    );

    // A mixed inventory becomes eligible through its Pi kind.
    let mixed: WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": [],
        "executors": [{"kind": "process", "models": []}, {"kind": "pi", "models": []}],
    }))
    .unwrap();
    store
        .record_inventory(worker_id.clone(), mixed, T0)
        .await
        .unwrap();
    let (committed, _) = store
        .claim_task(worker_id.clone(), claim(&manual.id), T0)
        .await
        .unwrap();
    assert_eq!(
        committed.executor_kind,
        protocol::ExecutorKind::Pi,
        "the incompatible process kind is never resolved"
    );

    // An explicit process claim for a manual Task is refused without committing.
    let explicit = submit(&store, "manual-2", manual_definition("manual two")).await;
    let mut request = claim(&explicit.id);
    request.executor_kind = Some(protocol::ExecutorKind::Process);
    let refused = store.claim_task(worker_id, request, T0).await.unwrap_err();
    assert!(
        matches!(refused, StoreError::InvalidTransition),
        "{refused:?}"
    );
    assert_eq!(
        store.get_task(explicit.id).await.unwrap().status,
        TaskStatus::Queued
    );
}

/// Auto Tasks keep their existing eligibility: a process-only Worker still claims them, and
/// the diagnostics and the Admin claimable list agree with the claim admission.
#[tokio::test]
async fn auto_completion_keeps_process_eligibility_and_diagnostics_agree() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = enrolled(&store).await;
    let process_only: WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": [],
        "executors": [{"kind": "process", "models": []}],
    }))
    .unwrap();
    store
        .record_inventory(worker_id.clone(), process_only, T0)
        .await
        .unwrap();
    store.approve_worker(worker_id.clone(), T0).await.unwrap();

    let auto = submit(&store, "auto", definition("auto")).await.id;
    let manual = submit(&store, "manual", manual_definition("manual"))
        .await
        .id;
    let online: HashSet<WorkerId> = [worker_id.clone()].into_iter().collect();

    let claimable = store
        .worker_detail(
            worker_id.clone(),
            online.clone(),
            Default::default(),
            store::access::WorkerView::Admin,
            16,
        )
        .await
        .unwrap()
        .claimable_task_ids;
    assert!(
        claimable.contains(&auto),
        "auto stays claimable: {claimable:?}"
    );
    assert!(
        !claimable.contains(&manual),
        "manual is ineligible here: {claimable:?}"
    );

    let auto_eligibility = store
        .task_eligibility_diagnostics(auto.clone(), online.clone(), T0)
        .await
        .unwrap();
    assert_eq!(auto_eligibility.diagnostics.online_eligible_worker_count, 1);
    let manual_eligibility = store
        .task_eligibility_diagnostics(manual, online, T0)
        .await
        .unwrap();
    assert_eq!(
        manual_eligibility.diagnostics.online_eligible_worker_count, 0,
        "diagnostics use the same completion-policy predicate as admission"
    );

    // The auto Task still claims onto the process Executor.
    let (committed, _) = store.claim_task(worker_id, claim(&auto), T0).await.unwrap();
    assert_eq!(committed.executor_kind, protocol::ExecutorKind::Process);
}

/// A soft named ACP preference resolves the ACP kind even when the Worker's default order
/// starts with another compatible kind; an unmatched alias falls back to ordinary routing.
#[tokio::test]
async fn preferred_executor_name_resolves_a_named_acp_kind() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = enrolled(&store).await;
    let inventory: WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 2,
        "capabilities": [],
        "executors": [
            {"kind": "claude", "models": []},
            {"kind": "acp", "name": "dsh", "models": ["deepseek-chat"]},
            {"kind": "acp", "name": "opencode", "models": ["anthropic/claude-sonnet-4"]}
        ],
    }))
    .unwrap();
    store
        .record_inventory(worker_id.clone(), inventory, T0)
        .await
        .unwrap();
    store.approve_worker(worker_id.clone(), T0).await.unwrap();

    let mut named = definition("named acp");
    named.routing.preferred_executor_name = Some("dsh".into());
    let named = submit(&store, "named-acp", named).await;
    let (committed, _) = store
        .claim_task(worker_id.clone(), claim(&named.id), T0)
        .await
        .unwrap();
    assert_eq!(committed.executor_kind, protocol::ExecutorKind::Acp);

    let mut unmatched = definition("unmatched acp alias");
    unmatched.routing.preferred_executor_name = Some("missing".into());
    let unmatched = submit(&store, "unmatched-acp", unmatched).await;
    let mut second = claim(&unmatched.id);
    second.slot_id = "slot-2".into();
    let (committed, _) = store.claim_task(worker_id, second, T0).await.unwrap();
    assert_eq!(
        committed.executor_kind,
        protocol::ExecutorKind::Claude,
        "an unmatched alias is soft and falls back to declaration order"
    );
}
