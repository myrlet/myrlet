//! Global Snapshot page bounds, Space and Role projections, and Worker inventory facts.

use std::collections::HashSet;

use protocol::{CreateSpaceRequest, PutRoleRequest, RoleName, SpaceId};
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::task::{definition, submit_at};
use common::T0;

#[tokio::test]
async fn snapshot_page_bound_reports_exact_truncation_and_newest_first_order() {
    let store = HubStore::open_in_memory().unwrap();
    let first = submit_at(&store, "first", definition("First"), T0).await;
    let second = submit_at(&store, "second", definition("Second"), T0 + 1).await;
    let third = submit_at(&store, "third", definition("Third"), T0 + 2).await;

    let bounded = store
        .list_snapshot(HashSet::new(), Default::default(), 2, T0 + 3)
        .await
        .unwrap();
    assert_eq!(bounded.total_tasks, 3);
    assert_eq!(bounded.tasks.len(), 2);
    assert!(bounded.tasks_truncated);
    let bounded_ids: Vec<_> = bounded.tasks.iter().map(|task| task.id.clone()).collect();
    assert_eq!(bounded_ids, [third.clone(), second.clone()]);

    let exact = store
        .list_snapshot(HashSet::new(), Default::default(), 3, T0 + 4)
        .await
        .unwrap();
    assert_eq!(exact.total_tasks, 3);
    assert_eq!(exact.tasks.len(), 3);
    assert!(!exact.tasks_truncated);
    let exact_ids: Vec<_> = exact.tasks.iter().map(|task| task.id.clone()).collect();
    assert_eq!(exact_ids, [third, second, first]);
}

#[tokio::test]
async fn snapshot_is_global_across_spaces_and_preserves_a_nullable_role() {
    let store = HubStore::open_in_memory().unwrap();
    for (id, name) in [("ops", "Operations"), ("empty", "Empty")] {
        store
            .create_space(
                CreateSpaceRequest {
                    id: SpaceId::new(id),
                    name: name.into(),
                },
                T0,
            )
            .await
            .unwrap();
    }
    let empty = store
        .list_snapshot(HashSet::new(), Default::default(), 100, T0 + 1)
        .await
        .unwrap();
    assert_eq!(empty.total_tasks, 0);
    assert!(empty.tasks.is_empty());
    assert!(!empty.tasks_truncated);

    let role_name = RoleName::new("reviewer").unwrap();
    let role: PutRoleRequest = serde_json::from_value(serde_json::json!({})).unwrap();
    store
        .put_role(role_name.clone(), role, T0 + 2)
        .await
        .unwrap();
    let general = submit_at(&store, "general", definition("General"), T0 + 3).await;
    let mut ops_definition = definition("Ops");
    ops_definition.space_id = SpaceId::new("ops");
    ops_definition.role = Some(role_name.clone());
    let ops = submit_at(&store, "ops", ops_definition, T0 + 4).await;

    let snapshot = store
        .list_snapshot(HashSet::new(), Default::default(), 100, T0 + 5)
        .await
        .unwrap();
    assert_eq!(snapshot.total_tasks, 2);
    assert_eq!(snapshot.tasks.len(), 2);
    assert!(!snapshot.tasks_truncated);
    let general_summary = snapshot
        .tasks
        .iter()
        .find(|task| task.id == general)
        .unwrap();
    assert_eq!(general_summary.space_id, SpaceId::new("general"));
    assert_eq!(general_summary.role, None);
    let ops_summary = snapshot.tasks.iter().find(|task| task.id == ops).unwrap();
    assert_eq!(ops_summary.space_id, SpaceId::new("ops"));
    assert_eq!(ops_summary.role.as_ref(), Some(&role_name));
    assert!(snapshot
        .tasks
        .iter()
        .all(|task| task.space_id != SpaceId::new("empty")));
}
