use super::*;

/// Detail and summary projections must both use the same authoritative edges.
#[test]
fn records_batch_dependency_edges_across_chunk_boundaries() {
    use protocol::TaskTreeDirection;

    let conn = initialized_connection();
    let tx = conn.unchecked_transaction().unwrap();

    let root = test_id("TREE", 0);
    let root_def = definition("root");
    seed_held(&tx, &root, &root, 1, &root_def, 1);

    // One unfinished sibling dependency, so every child's `blockedBy` is non-empty.
    let dep = test_id("DEP", 0);
    let dep_def: protocol::TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "dep",
        "prompt": "p",
        "parentTaskId": root.as_str(),
    }))
    .unwrap();
    seed_held(&tx, &dep, &root, 2, &dep_def, 1);
    crate::tasks::transition_task(
        &tx,
        &crate::task_row::load_task(&tx, &dep).unwrap(),
        TaskStatus::Queued,
        1,
    )
    .unwrap();

    // 600 children under the root: with the dependency and root the tree is 602 rows, two
    // 500-ID chunks.
    for index in 0..600 {
        let id = test_id("CHDR", index);
        let def: protocol::TaskDefinition = serde_json::from_value(serde_json::json!({
            "title": "child",
            "prompt": "p",
            "parentTaskId": root.as_str(),
            "dependencies": [{ "taskId": dep.as_str() }],
        }))
        .unwrap();
        seed_held(&tx, &id, &root, 2, &def, 1);
    }
    tx.commit().unwrap();

    // The Record tree fetches one edge set per batch of full records.
    let (tree, dep_queries) =
        count_statements_containing(&conn, "FROM task_dependencies", |conn| {
            get_task_tree(conn, &root, TaskTreeDirection::Descendants, 3, 1_000)
        })
        .unwrap();
    assert_eq!(
        dep_queries,
        tree.tasks.len().div_ceil(RECORD_BATCH),
        "one edge query per chunk"
    );
    assert_eq!(tree.tasks.len(), 602, "the tree crosses the 500-ID chunk");
    let first_chunk = tree
        .tasks
        .iter()
        .find(|task| task.id == test_id("CHDR", 0))
        .expect("child record");
    let second_chunk = tree
        .tasks
        .iter()
        .enumerate()
        .find(|(index, task)| *index >= 500 && task.id.as_str().starts_with("CHDR"))
        .map(|(_index, task)| task)
        .expect("a child record in the second 500-ID chunk");
    for child in [first_chunk, second_chunk] {
        assert_eq!(
            child.task.dependencies,
            vec![protocol::Dependency::finished(dep.clone())]
        );
        assert_eq!(child.blocked_by.len(), 1);
        assert_eq!(child.blocked_by[0].task_id, dep);
        assert_eq!(child.blocked_by[0].status, TaskStatus::Queued);
    }

    let (record, dep_queries) =
        count_statements_containing(&conn, "FROM task_dependencies", |conn| {
            get_task(conn, &test_id("CHDR", 0))
        })
        .unwrap();
    assert_eq!(dep_queries, 1, "one edge query for one record");
    assert_eq!(
        record.task.dependencies,
        vec![protocol::Dependency::finished(dep.clone())]
    );
    assert_eq!(record.blocked_by.len(), 1);
    assert_eq!(record.blocked_by[0].task_id, dep);

    // The Summary projection still loads declared dependencies (one statement per chunk)
    // and keeps both dependencies and blockedBy correct on each chunk.
    let (snapshot, dep_queries) =
        count_statements_containing(&conn, "FROM task_dependencies", |conn| {
            list_snapshot(conn, &HashSet::new(), &Default::default(), 1_000, 1)
        })
        .unwrap();
    assert_eq!(
        dep_queries, 2,
        "summaries load dependencies exactly once per 500-ID chunk"
    );
    let summary = snapshot
        .tasks
        .iter()
        .find(|task| task.id == test_id("CHDR", 0))
        .expect("child summary");
    let second_summary = snapshot
        .tasks
        .iter()
        .enumerate()
        .find(|(index, task)| *index >= 500 && task.id.as_str().starts_with("CHDR"))
        .map(|(_index, task)| task)
        .expect("a child summary in the second 500-ID chunk");
    for child in [summary, second_summary] {
        assert_eq!(
            child.dependencies,
            vec![protocol::Dependency::finished(dep.clone())]
        );
        assert_eq!(child.blocked_by.len(), 1);
        assert_eq!(child.blocked_by[0].task_id, dep);
    }
}

/// The one-hop related read costs a fixed number of statements for up to a full parameter
/// chunk of relatives, and only crossing `PARAM_CHUNK` adds statements.
///
/// This is the measured counterpart of the PR's structural claim: it pins the query count
/// itself, so a future projection that regresses to one statement per relative fails here.
#[test]
fn related_summary_statement_count_is_fixed_within_a_chunk() {
    let conn = initialized_connection();

    // A parent with N children; each child also declares the parent as a dependency, so both
    // the dependency and blocked-dependency projections have real rows to bind.
    let parent = test_id("PRNT", 0);
    let parent_def = definition("parent");
    let tx = conn.unchecked_transaction().unwrap();
    seed_held(&tx, &parent, &parent, 1, &parent_def, 1);
    tx.commit().unwrap();

    let add_children = |range: std::ops::Range<usize>| {
        let tx = conn.unchecked_transaction().unwrap();
        for index in range {
            let id = test_id("KD", index);
            let def: protocol::TaskDefinition = serde_json::from_value(serde_json::json!({
                "title": "child",
                "prompt": "p",
                "parentTaskId": parent.as_str(),
                "dependencies": [{ "taskId": parent.as_str() }],
            }))
            .unwrap();
            seed_held(&tx, &id, &parent, 2, &def, 1);
        }
        tx.commit().unwrap();
    };

    add_children(0..10);
    let ids: Vec<TaskId> = (0..10).map(|index| test_id("KD", index)).collect();
    let (small, small_count) =
        count_statements(&conn, |conn| related_summaries(conn, &ids)).unwrap();
    assert_eq!(small.len(), 10);
    assert!(small.iter().all(|summary| summary.blocked_by.len() == 1));
    // Measured: one row statement plus one batched dependency-edge statement (declared and
    // blocking dependencies share one query per chunk).
    assert_eq!(
        small_count, 2,
        "ten relatives cost two statements, saw {small_count}"
    );

    // Ten times as many relatives stay on the same statement count: the batched read is one
    // row statement plus one per derived lookup, not one per Task.
    add_children(10..100);
    let ids: Vec<TaskId> = (0..100).map(|index| test_id("KD", index)).collect();
    let (large, large_count) =
        count_statements(&conn, |conn| related_summaries(conn, &ids)).unwrap();
    assert_eq!(large.len(), 100);
    assert_eq!(
        small_count, large_count,
        "the related read is not proportional to the Task count within one parameter chunk"
    );

    // A full bounded page's worth of relatives keeps that same fixed count.
    let full: Vec<TaskId> = (0..crate::reads::PARAM_CHUNK)
        .map(|index| test_id("PG", index))
        .collect();
    let tx = conn.unchecked_transaction().unwrap();
    for id in &full {
        let def = definition("page child");
        seed_held(&tx, id, id, 1, &def, 0);
    }
    tx.commit().unwrap();
    let (page, page_count) =
        count_statements(&conn, |conn| related_summaries(conn, &full)).unwrap();
    assert_eq!(page.len(), crate::reads::PARAM_CHUNK);
    assert_eq!(
        small_count,
        page_count,
        "a full {} -Task page stays at {small_count} statements, saw {page_count}",
        crate::reads::PARAM_CHUNK
    );
    // Beyond one chunk the fixed lookups repeat per chunk, so the growth is linear in
    // chunks, never in Tasks.
    let beyond: Vec<TaskId> = (0..crate::reads::PARAM_CHUNK + 1)
        .map(|index| test_id("PG", index))
        .collect();
    let tx = conn.unchecked_transaction().unwrap();
    for id in beyond.iter().skip(crate::reads::PARAM_CHUNK) {
        let def = definition("overflow child");
        seed_held(&tx, id, id, 1, &def, 0);
    }
    tx.commit().unwrap();
    let (overflow, overflow_count) =
        count_statements(&conn, |conn| related_summaries(conn, &beyond)).unwrap();
    assert_eq!(overflow.len(), crate::reads::PARAM_CHUNK + 1);
    assert!(
        overflow_count > page_count && overflow_count <= page_count * 2,
        "the second chunk repeats the fixed lookups only once: {page_count} -> {overflow_count}"
    );
}

#[test]
fn dependency_edges_order_declared_and_blocking_views_by_dependency_id() {
    use protocol::DependencyCondition;

    let conn = initialized_connection();
    let dependent = test_id("EDGE", 40);
    let finished = test_id("EDGE", 10);
    let idle_settled = test_id("EDGE", 20);
    let closed_only = test_id("EDGE", 25);
    let running = test_id("EDGE", 30);
    let tx = conn.unchecked_transaction().unwrap();
    for id in [&finished, &idle_settled, &closed_only, &running] {
        seed_held(&tx, id, id, 1, &definition("prerequisite"), 1);
    }
    seed_held(&tx, &dependent, &dependent, 1, &definition("dependent"), 1);
    for (id, status) in [
        (&finished, "finished"),
        (&idle_settled, "running"),
        (&closed_only, "running"),
        (&running, "running"),
    ] {
        tx.execute(
            "UPDATE tasks SET status = ?1 WHERE id = ?2",
            params![status, id.as_str()],
        )
        .unwrap();
    }
    tx.execute(
        "INSERT INTO task_rounds (task_id, number, started_at_ms, ended_at_ms, reason) \
         VALUES (?1, 1, 1, 2, 'idle')",
        params![idle_settled.as_str()],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO task_rounds (task_id, number, started_at_ms, ended_at_ms, reason) \
         VALUES (?1, 1, 1, 2, 'closed')",
        params![closed_only.as_str()],
    )
    .unwrap();
    // Edges are inserted out of dependency-ID order on purpose.
    for (dependency, condition) in [
        (&running, "finished"),
        (&closed_only, "idle"),
        (&finished, "idle"),
        (&idle_settled, "idle"),
    ] {
        tx.execute(
            "INSERT INTO task_dependencies (task_id, depends_on_task_id, condition) \
             VALUES (?1, ?2, ?3)",
            params![dependent.as_str(), dependency.as_str(), condition],
        )
        .unwrap();
    }
    tx.commit().unwrap();

    let declared = dependencies(&conn, &dependent).unwrap();
    let declared_ids: Vec<TaskId> = declared
        .iter()
        .map(|dependency| dependency.task_id.clone())
        .collect();
    assert_eq!(
        declared_ids,
        vec![
            finished.clone(),
            idle_settled.clone(),
            closed_only.clone(),
            running.clone()
        ]
    );
    let conditions: Vec<DependencyCondition> = declared
        .iter()
        .map(|dependency| dependency.condition)
        .collect();
    assert_eq!(
        conditions,
        vec![
            DependencyCondition::Idle,
            DependencyCondition::Idle,
            DependencyCondition::Idle,
            DependencyCondition::Finished
        ]
    );

    let blocked = blocked_dependencies(&conn, &dependent).unwrap();
    let blocked_ids: Vec<TaskId> = blocked
        .iter()
        .map(|dependency| dependency.task_id.clone())
        .collect();
    assert_eq!(blocked_ids, vec![closed_only.clone(), running.clone()]);
    assert_eq!(blocked[0].condition, DependencyCondition::Idle);
    assert_eq!(blocked[0].status, TaskStatus::Running);
    assert_eq!(blocked[1].condition, DependencyCondition::Finished);

    let summary = list_snapshot(&conn, &HashSet::new(), &Default::default(), 100, 1)
        .unwrap()
        .tasks
        .into_iter()
        .find(|task| task.id == dependent)
        .unwrap();
    assert_eq!(summary.dependencies, declared);
    assert_eq!(summary.blocked_by, blocked);
}

#[test]
fn batched_row_loader_preserves_caller_order_and_reports_missing_ids() {
    let conn = initialized_connection();
    seed(&conn, 0, 3, 1);
    let ids = vec![seed_id(0, 2), seed_id(0, 0), seed_id(0, 1)];
    let rows = batch::load_rows_by_ids(&conn, &ids, batch::Projection::Summary).unwrap();
    let loaded: Vec<TaskId> = rows.iter().map(|row| row.id.clone()).collect();
    assert_eq!(loaded, ids);
    assert!(related_summaries(&conn, &[]).unwrap().is_empty());

    let missing = test_id("MSS", 0);
    let error = batch::load_rows_by_ids(
        &conn,
        &[ids[0].clone(), missing],
        batch::Projection::Summary,
    )
    .unwrap_err();
    assert!(matches!(error, StoreError::NotFound));

    // Duplicate requested IDs keep the prior `NotFound` behavior rather than duplicating rows.
    let duplicate = batch::load_rows_by_ids(
        &conn,
        &[ids[0].clone(), ids[0].clone()],
        batch::Projection::Summary,
    );
    assert!(matches!(duplicate, Err(StoreError::NotFound)));
}
