//! Routing eligibility diagnostics over Worker trust, inventory, Space, and Task state.

use protocol::{
    CreateCapabilityRequest, ExecutorKind, PutSpaceGrantRequest, SpaceAccessLevel, SpaceId,
    WorkerId, WorkerInventory, WorkerUpdateRequest,
};

use crate::common::space::create_space;
use crate::support::*;

fn listed(name: &str) -> CreateCapabilityRequest {
    CreateCapabilityRequest {
        name: name.into(),
        description: "test capability".into(),
    }
}

fn worker_inventory(slots: u16, capabilities: &[&str], executors: &[&str]) -> WorkerInventory {
    serde_json::from_value(serde_json::json!({
        "slots": slots,
        "capabilities": capabilities,
        "executors": executors
            .iter()
            .map(|kind| serde_json::json!({ "kind": kind, "models": [] }))
            .collect::<Vec<_>>(),
    }))
    .unwrap()
}

async fn approved_worker(
    store: &HubStore,
    id: &str,
    capabilities: &[&str],
    executors: &[&str],
) -> WorkerId {
    let (worker_id, _) = pair_as(store, id).await;
    store
        .record_inventory(
            worker_id.clone(),
            worker_inventory(1, capabilities, executors),
            T0,
        )
        .await
        .unwrap();
    store.approve_worker(worker_id.clone(), T0).await.unwrap();
    worker_id
}

fn online(workers: &[WorkerId]) -> HashSet<WorkerId> {
    workers.iter().cloned().collect()
}

#[tokio::test]
async fn eligibility_diagnostics_exclude_pending_draining_revoked_and_inventoryless_workers() {
    let store = HubStore::open_in_memory().unwrap();
    store.add_capability(listed("gpu"), T0).await.unwrap();

    let (pending, _) = pair_as(&store, "00000000000A0000").await;
    store
        .record_inventory(
            pending.clone(),
            worker_inventory(1, &["gpu"], &["codex"]),
            T0,
        )
        .await
        .unwrap();

    let (draining, _) = pair_as(&store, "00000000000B0000").await;
    store
        .record_inventory(
            draining.clone(),
            worker_inventory(1, &["gpu"], &["codex"]),
            T0,
        )
        .await
        .unwrap();
    store.approve_worker(draining.clone(), T0).await.unwrap();
    store
        .update_worker_attributes(
            draining.clone(),
            WorkerUpdateRequest {
                draining: Some(true),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();

    let (revoked, _) = pair_as(&store, "00000000000C0000").await;
    store
        .record_inventory(
            revoked.clone(),
            worker_inventory(1, &["gpu"], &["codex"]),
            T0,
        )
        .await
        .unwrap();
    store.approve_worker(revoked.clone(), T0).await.unwrap();
    store.revoke_worker(revoked.clone(), T0).await.unwrap();

    let (inventoryless, _) = pair_as(&store, "00000000000E0000").await;
    store
        .approve_worker(inventoryless.clone(), T0)
        .await
        .unwrap();

    let mut task = definition("needs gpu");
    task.routing.required_capabilities = vec!["gpu".into()];
    task.routing.preferred_executor_kind = Some(ExecutorKind::Codex);
    let task = submit(&store, "gpu-task", task).await;
    let mut online_workers = vec![pending.clone(), draining.clone(), revoked, inventoryless];

    let diagnosed = store
        .task_eligibility_diagnostics(task.id.clone(), online(&online_workers), T0)
        .await
        .unwrap();
    assert_eq!(diagnosed.diagnostics.online_eligible_worker_count, 0);
    assert_eq!(diagnosed.diagnostics.missing_capabilities, ["gpu"]);
    assert_eq!(
        diagnosed
            .diagnostics
            .worker_with_preferred_executor_kind_online,
        Some(false)
    );
    assert_eq!(diagnosed.diagnostics.queued_for_ms, Some(0));

    // An approved, non-draining Worker with zero Slots covers fleet-level capability and
    // Executor hints, but never counts as able to run the Task.
    let (slotless, _) = pair_as(&store, "00000000000D0000").await;
    store
        .record_inventory(
            slotless.clone(),
            worker_inventory(0, &["gpu"], &["codex"]),
            T0,
        )
        .await
        .unwrap();
    store.approve_worker(slotless.clone(), T0).await.unwrap();
    online_workers.push(slotless);

    let covered = store
        .task_eligibility_diagnostics(task.id.clone(), online(&online_workers), T0)
        .await
        .unwrap();
    assert_eq!(covered.diagnostics.online_eligible_worker_count, 0);
    assert!(covered.diagnostics.missing_capabilities.is_empty());
    assert_eq!(
        covered
            .diagnostics
            .worker_with_preferred_executor_kind_online,
        Some(true)
    );

    store.approve_worker(pending.clone(), T0).await.unwrap();
    let approved = store
        .task_eligibility_diagnostics(task.id.clone(), online(&online_workers), T0)
        .await
        .unwrap();
    assert_eq!(approved.diagnostics.online_eligible_worker_count, 1);
    assert!(approved.diagnostics.missing_capabilities.is_empty());
    assert_eq!(
        approved
            .diagnostics
            .worker_with_preferred_executor_kind_online,
        Some(true)
    );

    store
        .update_worker_attributes(
            pending,
            WorkerUpdateRequest {
                draining: Some(true),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
    let drained = store
        .task_eligibility_diagnostics(task.id, online(&online_workers), T0)
        .await
        .unwrap();
    assert_eq!(drained.diagnostics.online_eligible_worker_count, 0);
    assert!(drained.diagnostics.missing_capabilities.is_empty());
    assert_eq!(
        drained
            .diagnostics
            .worker_with_preferred_executor_kind_online,
        Some(true)
    );
}

#[tokio::test]
async fn eligibility_diagnostics_require_collaborate_access_for_worker_count_only() {
    let store = HubStore::open_in_memory().unwrap();
    create_space(&store, "ops").await;
    store.add_capability(listed("gpu"), T0).await.unwrap();

    let no_grant = approved_worker(&store, "00000000000A0000", &["gpu"], &["claude"]).await;
    let read_only = approved_worker(&store, "00000000000B0000", &["gpu"], &["claude"]).await;
    let collaborator = approved_worker(&store, "00000000000C0000", &["gpu"], &["claude"]).await;
    let ops = SpaceId::new("ops");
    store
        .put_space_grant(
            ops.clone(),
            read_only.clone(),
            PutSpaceGrantRequest {
                level: SpaceAccessLevel::Read,
            },
            T0,
        )
        .await
        .unwrap();

    let mut task = definition("ops gpu task");
    task.space_id = ops.clone();
    task.routing.required_capabilities = vec!["gpu".into()];
    task.routing.preferred_executor_kind = Some(ExecutorKind::Claude);
    let task = submit(&store, "ops-task", task).await;
    let workers = vec![no_grant, read_only, collaborator.clone()];

    let before = store
        .task_eligibility_diagnostics(task.id.clone(), online(&workers), T0)
        .await
        .unwrap();
    assert!(before.claimable);
    assert_eq!(before.diagnostics.online_eligible_worker_count, 0);
    assert!(before.diagnostics.missing_capabilities.is_empty());
    assert_eq!(
        before
            .diagnostics
            .worker_with_preferred_executor_kind_online,
        Some(true)
    );

    store
        .put_space_grant(
            ops,
            collaborator,
            PutSpaceGrantRequest {
                level: SpaceAccessLevel::Collaborate,
            },
            T0 + 1,
        )
        .await
        .unwrap();
    let after = store
        .task_eligibility_diagnostics(task.id, online(&workers), T0 + 1)
        .await
        .unwrap();
    assert_eq!(after.diagnostics.online_eligible_worker_count, 1);
}

#[tokio::test]
async fn eligibility_diagnostics_order_missing_capabilities_and_apply_executor_compatibility() {
    let store = HubStore::open_in_memory().unwrap();
    for name in ["alpha", "beta", "gamma"] {
        store.add_capability(listed(name), T0).await.unwrap();
    }
    let worker = approved_worker(&store, "00000000000A0000", &["beta"], &["process"]).await;
    let online = online(&[worker]);

    let mut missing = definition("ordered missing");
    missing.routing.required_capabilities = vec!["gamma".into(), "beta".into(), "alpha".into()];
    missing.routing.preferred_executor_kind = Some(ExecutorKind::Claude);
    let missing = submit(&store, "missing", missing).await;
    let missing = store
        .task_eligibility_diagnostics(missing.id, online.clone(), T0)
        .await
        .unwrap();
    assert_eq!(missing.diagnostics.online_eligible_worker_count, 0);
    assert_eq!(missing.diagnostics.missing_capabilities, ["gamma", "alpha"]);
    assert_eq!(
        missing
            .diagnostics
            .worker_with_preferred_executor_kind_online,
        Some(false)
    );

    let mut unmatched_soft = definition("unmatched soft preference");
    unmatched_soft.routing.preferred_executor_kind = Some(ExecutorKind::Codex);
    let unmatched_soft = submit(&store, "unmatched-soft", unmatched_soft).await;
    let unmatched_soft = store
        .task_eligibility_diagnostics(unmatched_soft.id, online.clone(), T0)
        .await
        .unwrap();
    assert_eq!(
        unmatched_soft.diagnostics.online_eligible_worker_count, 1,
        "a soft preferred Executor never makes an otherwise eligible Worker ineligible"
    );
    assert_eq!(
        unmatched_soft
            .diagnostics
            .worker_with_preferred_executor_kind_online,
        Some(false)
    );

    let mut auto_process = definition("auto process");
    auto_process.routing.preferred_executor_kind = Some(ExecutorKind::Process);
    let auto_process = submit(&store, "auto-process", auto_process).await;
    let auto_process = store
        .task_eligibility_diagnostics(auto_process.id, online.clone(), T0)
        .await
        .unwrap();
    assert_eq!(auto_process.diagnostics.online_eligible_worker_count, 1);
    assert_eq!(
        auto_process
            .diagnostics
            .worker_with_preferred_executor_kind_online,
        Some(true)
    );

    let mut manual_process = manual_definition("manual process");
    manual_process.routing.preferred_executor_kind = Some(ExecutorKind::Process);
    let manual_process = submit(&store, "manual-process", manual_process).await;
    let manual_process = store
        .task_eligibility_diagnostics(manual_process.id, online, T0)
        .await
        .unwrap();
    assert_eq!(manual_process.diagnostics.online_eligible_worker_count, 0);
    assert_eq!(
        manual_process
            .diagnostics
            .worker_with_preferred_executor_kind_online,
        Some(false),
        "an online Process Executor does not match a Manual preference"
    );
}

#[tokio::test]
async fn eligibility_queued_elapsed_is_present_only_for_queued_tasks() {
    let store = HubStore::open_in_memory().unwrap();
    let (queued, _, _) = store
        .create_task(
            "queued".into(),
            definition("queued"),
            Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    let queued = store
        .task_eligibility_diagnostics(queued.id, HashSet::new(), T0 + 12_345)
        .await
        .unwrap();
    assert_eq!(queued.diagnostics.queued_for_ms, Some(12_345));

    let root = submit(&store, "root", definition("root")).await;
    let prerequisite = submit(&store, "prerequisite", child("prerequisite", &root.id)).await;
    let mut blocked_definition = child("blocked", &root.id);
    blocked_definition.dependencies = vec![protocol::Dependency::finished(prerequisite.id.clone())];
    let blocked = submit(&store, "blocked", blocked_definition).await;
    assert_eq!(blocked.status, TaskStatus::Held);
    let held = store
        .task_eligibility_diagnostics(blocked.id, HashSet::new(), T0 + 7_000)
        .await
        .unwrap();
    assert_eq!(held.diagnostics.queued_for_ms, None);

    let draft = store
        .create_draft(
            "draft".into(),
            definition("draft"),
            Coordinator::admin(),
            T0,
        )
        .await
        .unwrap()
        .0;
    let draft = store
        .task_eligibility_diagnostics(draft.id, HashSet::new(), T0 + 9_000)
        .await
        .unwrap();
    assert_eq!(draft.diagnostics.queued_for_ms, None);
}
