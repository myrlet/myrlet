//! A committed claim survives a later reconnect and inventory change: the Slot, Executor
//! kind, and reporting path stay those the Task was claimed with.

use std::collections::HashSet;

use protocol::ResultReportRequest;
use store::HubStore;

use super::helpers::{
    approve, claim, connect, definition, inventory, list_capability, pair, worker, T0,
};
use crate::common::rounds::{begin_first, progress};
use crate::common::task::submit;

fn result(observed_at_ms: i64, text: &str) -> ResultReportRequest {
    serde_json::from_value(serde_json::json!({ "observedAtMs": observed_at_ms, "text": text }))
        .unwrap()
}

#[tokio::test]
async fn claim_next_filters_the_requested_executor_before_the_candidate_limit() {
    use crate::common::task::{definition, manual_definition, submit_at};
    use protocol::{ClaimNextRequest, ExecutorKind};

    let store = HubStore::open_in_memory().unwrap();
    pair(&store).await;
    let mut reported = inventory(&[]);
    reported.executors.push(ExecutorKind::Process.into());
    connect(&store, reported).await;
    approve(&store).await;

    // A full page can run on Claude, but none can run on the requested Process.
    for i in 0..256 {
        submit(&store, &format!("manual-{i}"), manual_definition("manual")).await;
    }
    let eligible = submit_at(&store, "auto", definition("auto"), T0 + 1).await;
    let request = ClaimNextRequest {
        slot_id: None,
        executor_kind: Some(ExecutorKind::Process),
        capabilities: vec![],
    };
    let (claim, _) = store
        .claim_next(worker(), request.clone(), T0 + 2)
        .await
        .unwrap()
        .expect("the earlier manual Tasks must not starve an eligible Task");
    assert_eq!(claim.task_id, eligible);
    assert_eq!(claim.executor_kind, ExecutorKind::Process);

    let (replay, event) = store
        .claim_next(worker(), request, T0 + 3)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replay.task_id, eligible);
    assert!(event.is_none());
}

#[tokio::test]
async fn an_in_flight_claim_survives_a_later_inventory_change() {
    let store = HubStore::open_in_memory().unwrap();
    list_capability(&store, "shell").await;
    pair(&store).await;
    connect(&store, inventory(&["shell"])).await;
    approve(&store).await;

    let first_id = submit(&store, "committed", definition("shell")).await;
    let (committed, _) = store
        .claim_task(worker(), claim(&first_id), T0)
        .await
        .unwrap();
    assert_eq!(committed.slot_id.as_str(), "slot-1");
    store
        .report_lifecycle(worker(), first_id.clone(), begin_first(T0), T0)
        .await
        .unwrap();

    // The Worker reconnects with a new inventory; the committed claim is untouched.
    connect(&store, inventory(&["shell"])).await;
    store
        .record_progress(
            worker(),
            first_id.clone(),
            progress(1, "still reporting"),
            T0,
        )
        .await
        .unwrap();
    store
        .record_result(worker(), first_id.clone(), result(2, "# Findings"), T0)
        .await
        .unwrap();

    let view = store.get_task(first_id).await.unwrap();
    assert_eq!(view.claimed_worker_id, Some(worker()));
    assert_eq!(view.slot_id.as_ref().unwrap().as_str(), "slot-1");
    assert_eq!(
        view.deliverable
            .result
            .as_ref()
            .map(|r| r.markdown.as_str()),
        Some("# Findings")
    );
}

#[tokio::test]
async fn executor_model_lists_round_trip_through_worker_reads() {
    let store = HubStore::open_in_memory().unwrap();
    pair(&store).await;
    let reported: protocol::WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 2,
        "capabilities": [],
        "executors": [
            {"kind": "claude", "models": ["claude-sonnet-5-5", "claude-opus-5-5"]},
            {"kind": "codex", "models": []},
        ],
    }))
    .unwrap();
    connect(&store, reported).await;

    let snapshot = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    let inventory = snapshot[0].inventory.as_ref().unwrap();
    assert_eq!(inventory.executors[0].kind.as_str(), "claude");
    assert_eq!(
        inventory.executors[0].models,
        ["claude-sonnet-5-5", "claude-opus-5-5"]
    );
    assert_eq!(inventory.executors[1].kind.as_str(), "codex");
    assert!(inventory.executors[1].models.is_empty());

    let detail = store
        .worker_detail(
            worker(),
            HashSet::new(),
            Default::default(),
            store::access::WorkerView::Admin,
            10,
        )
        .await
        .unwrap();
    let inventory = detail.worker.inventory.as_ref().unwrap();
    assert_eq!(
        inventory.executors[0].models,
        ["claude-sonnet-5-5", "claude-opus-5-5"]
    );
    assert_eq!(inventory.executors[1].kind.as_str(), "codex");
}

#[tokio::test]
async fn unknown_reported_capabilities_are_derived_and_never_stored() {
    let store = HubStore::open_in_memory().unwrap();
    list_capability(&store, "shell").await;
    pair(&store).await;
    // The Worker reports one listed and one unlisted name; the Hub accepts the report.
    let reported: protocol::WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": ["shell", "gone"],
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap();
    connect(&store, reported).await;
    let snapshot = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(snapshot[0].unknown_capabilities, vec!["gone".to_string()]);

    // Removing the listed name does not edit the stored report; it just moves to unknown.
    store.remove_capability("shell".into(), T0).await.unwrap();
    let snapshot = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    // Preserve the reported order rather than reordering the derived list.
    assert_eq!(
        snapshot[0].unknown_capabilities,
        vec!["shell".to_string(), "gone".to_string()]
    );
    assert_eq!(
        snapshot[0].inventory.as_ref().unwrap().capabilities,
        vec!["shell".to_string(), "gone".to_string()]
    );
}

fn inventory_with_os(
    capabilities: &[&str],
    os_family: Option<protocol::OsFamily>,
) -> protocol::WorkerInventory {
    let mut reported = inventory(capabilities);
    reported.os_family = os_family;
    reported
}

#[tokio::test]
async fn os_family_flows_through_inventory_projections_and_clears_on_repair() {
    let store = HubStore::open_in_memory().unwrap();
    list_capability(&store, "shell").await;
    pair(&store).await;
    let reported: protocol::WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 2,
        "capabilities": ["shell"],
        "executors": [{"kind": "claude", "models": []}],
        "osFamily": "linux",
    }))
    .unwrap();
    connect(&store, reported).await;
    approve(&store).await;

    // No metrics sample exists, yet the display value still projects everywhere.
    let snapshot = store
        .get_worker(worker(), HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(
        snapshot.inventory.as_ref().unwrap().os_family,
        Some(protocol::OsFamily::Linux)
    );
    assert_eq!(
        snapshot.metrics.freshness,
        protocol::MetricsFreshness::NeverReported
    );
    let listed = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(
        listed[0].inventory.as_ref().unwrap().os_family,
        Some(protocol::OsFamily::Linux)
    );
    for caller in [
        store::access::WorkerView::Owner,
        store::access::WorkerView::Admin,
    ] {
        let detail = store
            .worker_detail(worker(), HashSet::new(), Default::default(), caller, 10)
            .await
            .unwrap();
        assert_eq!(
            detail.worker.inventory.as_ref().unwrap().os_family,
            Some(protocol::OsFamily::Linux)
        );
    }

    // Reconnect with changed inventory updates the latest value without history.
    connect(
        &store,
        inventory_with_os(&["shell"], Some(protocol::OsFamily::Macos)),
    )
    .await;
    let detail = store
        .worker_detail(
            worker(),
            HashSet::new(),
            Default::default(),
            store::access::WorkerView::Admin,
            10,
        )
        .await
        .unwrap();
    assert_eq!(
        detail.worker.inventory.as_ref().unwrap().os_family,
        Some(protocol::OsFamily::Macos)
    );

    // Re-pairing clears the whole inventory, so no stale OS survives the clear.
    store.revoke_worker(worker(), T0).await.unwrap();
    let (repaired, _credential) = pair(&store).await;
    assert_eq!(repaired, worker());
    let cleared = store
        .get_worker(worker(), HashSet::new(), Default::default())
        .await
        .unwrap();
    assert!(cleared.inventory.is_none());
}

#[tokio::test]
async fn os_family_never_changes_claims_or_authorization_outcomes() {
    let store = HubStore::open_in_memory().unwrap();
    list_capability(&store, "shell").await;
    let (a, credential_a) =
        crate::common::worker::pair_as(&store, crate::common::worker::WORKER).await;
    let (b, credential_b) =
        crate::common::worker::pair_as(&store, crate::common::worker::OTHER).await;
    for (worker_id, os_family) in [
        (&a, protocol::OsFamily::Linux),
        (&b, protocol::OsFamily::Macos),
    ] {
        let reported = inventory_with_os(&["shell"], Some(os_family));
        store
            .record_inventory(worker_id.clone(), reported, T0)
            .await
            .unwrap();
        store.approve_worker(worker_id.clone(), T0).await.unwrap();
    }
    assert_eq!(
        store
            .authenticate_worker(credential_a)
            .await
            .unwrap()
            .permission_tier,
        protocol::PermissionTier::Worker
    );
    assert_eq!(
        store
            .authenticate_worker(credential_b)
            .await
            .unwrap()
            .permission_tier,
        protocol::PermissionTier::Worker
    );

    let def = definition("shell");
    let first_id = submit(&store, "a", def.clone()).await;
    let second_id = submit(&store, "b", def.clone()).await;
    for (worker_id, task_id) in [(&a, &first_id), (&b, &second_id)] {
        let detail = store
            .worker_detail(
                worker_id.clone(),
                HashSet::new(),
                Default::default(),
                store::access::WorkerView::Admin,
                10,
            )
            .await
            .unwrap();
        assert_eq!(
            detail.worker.inventory.as_ref().unwrap().os_family,
            Some(if *worker_id == a {
                protocol::OsFamily::Linux
            } else {
                protocol::OsFamily::Macos
            })
        );
        assert!(detail.worker.is_schedulable());
        assert!(store
            .scheduling_workers(HashSet::from([worker_id.clone()]))
            .await
            .unwrap()
            .iter()
            .any(|candidate| candidate.worker_id == *worker_id && candidate.supports(&def)));
        assert!(detail.claimable_task_ids.contains(task_id));
        store
            .claim_task(worker_id.clone(), claim(task_id), T0)
            .await
            .unwrap();
    }
}
