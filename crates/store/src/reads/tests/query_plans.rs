use super::*;

#[test]
fn queued_pages_seek_past_the_cursor_and_into_lower_priorities() {
    let conn = initialized_connection();
    for with_grant in [false, true] {
        let plan = crate::query_plan::explain(
            &conn,
            &format!("EXPLAIN QUERY PLAN {}", queued_keyset_sql(with_grant)),
        )
        .unwrap()
        .join("\n");
        assert!(
            plan.contains("priority=? AND (created_at_ms,id)>"),
            "{plan}"
        );
        assert!(plan.contains("priority<?"), "{plan}");
        assert!(!plan.contains("TEMP B-TREE"), "{plan}");
    }
}

#[test]
fn claim_scan_uses_priority_order_and_looks_up_each_grant_by_key() {
    let conn = initialized_connection();
    let plan = crate::query_plan::explain(
        &conn,
        &format!("EXPLAIN QUERY PLAN {}", queued_keyset_sql(true)),
    )
    .unwrap()
    .join("\n");
    assert!(
        plan.contains("SEARCH tasks USING INDEX idx_tasks_queued_order"),
        "{plan}"
    );
    assert!(
        plan.contains("SEARCH g USING INDEX")
            && plan.contains("worker_id=?")
            && plan.contains("space_id=?"),
        "{plan}"
    );
    assert!(!plan.contains("TEMP B-TREE"), "{plan}");
}

#[test]
fn batched_relation_queries_use_primary_key_indexes_without_sorting() {
    let conn = initialized_connection();

    let edges = batch::explain_dependency_edges(&conn).unwrap().join("\n");
    assert!(edges.contains("SEARCH d USING INDEX"), "{edges}");
    assert!(edges.contains("task_dependencies"), "{edges}");
    assert!(edges.contains("SEARCH t USING INDEX"), "{edges}");
    assert!(edges.contains("SEARCH r USING INDEX"), "{edges}");
    assert!(!edges.contains("TEMP B-TREE"), "{edges}");

    let subtree = batch::explain_subtree_counts(&conn).unwrap().join("\n");
    assert!(subtree.contains("SEARCH tasks USING"), "{subtree}");
    assert!(
        subtree
            .contains("SEARCH t USING COVERING INDEX idx_tasks_parent_created (parent_task_id=?)"),
        "{subtree}"
    );
    assert!(!subtree.contains("SCAN CONSTANT ROW"), "{subtree}");
    assert!(!subtree.contains("SCAN tasks"), "{subtree}");

    let activity = batch::explain_activity_counts(&conn).unwrap().join("\n");
    assert!(
        activity.contains("SEARCH task_activity USING COVERING INDEX"),
        "{activity}"
    );
    assert!(activity.contains("(task_id=?)"), "{activity}");

    let artifacts = batch::explain_artifacts(&conn).unwrap().join("\n");
    assert!(
        artifacts.contains("SEARCH task_artifacts USING INDEX"),
        "{artifacts}"
    );
    assert!(artifacts.contains("(task_id=?)"), "{artifacts}");
    assert!(!artifacts.contains("TEMP B-TREE"), "{artifacts}");

    let links = batch::explain_links(&conn).unwrap().join("\n");
    assert!(links.contains("SEARCH task_links USING INDEX"), "{links}");
    assert!(links.contains("(task_id=?)"), "{links}");
    assert!(!links.contains("TEMP B-TREE"), "{links}");

    let positions = queue::explain_queued_positions(&conn).unwrap().join("\n");
    assert!(
        positions.contains("SEARCH tasks USING INDEX"),
        "{positions}"
    );
    assert!(positions.contains("(id=?)"), "{positions}");
    assert!(!positions.contains("TEMP B-TREE"), "{positions}");
}

#[test]
fn filtered_task_list_plans_seek_indexes_with_a_deterministic_cursor_order() {
    let conn = initialized_connection();
    let plan = |query: &TaskListQuery| explain_task_list(&conn, query).unwrap().join("\n");

    let plan_text = plan(&TaskListQuery::default());
    assert!(plan_text.contains("idx_tasks_created"), "{plan_text}");
    assert!(!plan_text.contains("TEMP B-TREE"), "{plan_text}");

    let cursor = TaskCursor {
        created_at_ms: 10,
        id: test_id("CR", 0),
    }
    .encode();
    let plan_text = plan(&TaskListQuery {
        cursor: Some(cursor),
        ..Default::default()
    });
    assert!(plan_text.contains("(created_at_ms,id)<"), "{plan_text}");
    assert!(!plan_text.contains("TEMP B-TREE"), "{plan_text}");

    let plan_text = plan(&TaskListQuery {
        space_id: Some(SpaceId::new("general")),
        ..Default::default()
    });
    assert!(
        plan_text.contains("SEARCH t USING INDEX idx_tasks_space_created"),
        "{plan_text}"
    );
    assert!(!plan_text.contains("TEMP B-TREE"), "{plan_text}");

    let plan_text = plan(&TaskListQuery {
        status: Some(TaskStatus::Finished),
        ..Default::default()
    });
    assert!(
        plan_text.contains("SEARCH t USING INDEX idx_tasks_status_created_id"),
        "{plan_text}"
    );
    assert!(!plan_text.contains("TEMP B-TREE"), "{plan_text}");

    let plan_text = plan(&TaskListQuery {
        parent_task_id: Some(test_id("PAR", 0)),
        ..Default::default()
    });
    assert!(
        plan_text.contains("SEARCH t USING INDEX idx_tasks_parent_created"),
        "{plan_text}"
    );
    assert!(!plan_text.contains("TEMP B-TREE"), "{plan_text}");

    let owner = WorkerId::new("0000000000000001").unwrap();
    let plan_text = plan(&TaskListQuery {
        owner_worker_id: Some(owner.clone()),
        ..Default::default()
    });
    assert!(
        plan_text.contains("SEARCH t USING INDEX idx_tasks_owner_created"),
        "{plan_text}"
    );
    assert!(!plan_text.contains("TEMP B-TREE"), "{plan_text}");

    let count = list::explain_task_count(
        &conn,
        &TaskListQuery {
            status: Some(TaskStatus::Finished),
            ..Default::default()
        },
    )
    .unwrap()
    .join("\n");
    assert!(
        count.contains("USING COVERING INDEX idx_tasks_status_created_id"),
        "{count}"
    );
    assert!(!count.contains("TEMP B-TREE"), "{count}");

    insert_worker(&conn, &owner);
    let scoped = list::explain_task_list_for_worker(&conn, &TaskListQuery::default(), &owner)
        .unwrap()
        .join("\n");
    assert!(scoped.contains("idx_tasks_created"), "{scoped}");
    assert!(scoped.contains("space_worker_grants"), "{scoped}");
    assert!(!scoped.contains("TEMP B-TREE"), "{scoped}");
}

#[test]
fn task_tree_walks_use_the_task_primary_key_and_parent_indexes() {
    let conn = initialized_connection();
    let ancestors = tree::explain_tree(&conn, TaskTreeDirection::Ancestors)
        .unwrap()
        .join("\n");
    assert!(
        ancestors.contains("SEARCH tasks USING INDEX"),
        "{ancestors}"
    );
    assert!(ancestors.contains("SEARCH t USING INDEX"), "{ancestors}");

    let descendants = tree::explain_tree(&conn, TaskTreeDirection::Descendants)
        .unwrap()
        .join("\n");
    assert!(
        descendants.contains("SEARCH tasks USING COVERING INDEX"),
        "{descendants}"
    );
    assert!(
        descendants
            .contains("SEARCH t USING COVERING INDEX idx_tasks_parent_created (parent_task_id=?)"),
        "{descendants}"
    );
}
