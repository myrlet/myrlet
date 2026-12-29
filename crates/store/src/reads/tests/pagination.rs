use super::*;

#[test]
fn large_task_pages_resume_at_the_last_delivered_summary_and_clip_the_tree() {
    let conn = initialized_connection();
    let tx = conn.unchecked_transaction().unwrap();
    let root = TaskId::new("0000000000000000").unwrap();
    let mut def = definition(&"树".repeat(256));
    let mut expected = Vec::new();
    for index in 0..1800 {
        let id = TaskId::new(format!("{index:016}")).unwrap();
        def.parent_task_id = (index > 0).then(|| root.clone());
        def.prompt = if index < 40 {
            "p".repeat(64 * 1024)
        } else {
            "p".into()
        };
        seed_held(&tx, &id, &root, if index == 0 { 1 } else { 2 }, &def, 0);
        expected.push(id);
    }
    tx.commit().unwrap();
    let tree = get_task_tree(&conn, &root, TaskTreeDirection::Descendants, 3, 500).unwrap();
    assert!(tree.truncated && (1..40).contains(&tree.tasks.len()));
    assert!(serde_json::to_vec(&tree.tasks).unwrap().len() <= 2 * 1024 * 1024);
    let mut query = TaskListQuery {
        limit: Some(2000),
        ..Default::default()
    };
    let mut seen = Vec::new();
    loop {
        let page = list_tasks(&conn, &query).unwrap();
        assert!(!page.tasks.is_empty());
        assert!(serde_json::to_vec(&page.tasks).unwrap().len() <= 2 * 1024 * 1024);
        if seen.is_empty() {
            assert!(page.truncated);
        }
        seen.extend(page.tasks.into_iter().map(|task| task.id));
        assert!(seen.len() <= expected.len());
        if !page.truncated {
            break;
        }
        query.cursor = Some(page.next_cursor.unwrap());
    }
    expected.reverse();
    assert_eq!(seen, expected);
}

#[test]
fn task_list_cursor_breaks_equal_timestamp_ties_by_id_without_skipping_or_repeating() {
    let conn = initialized_connection();
    seed(&conn, 0, 25, 1);

    let mut query = TaskListQuery {
        limit: Some(7),
        ..Default::default()
    };
    let mut seen = Vec::new();
    let mut pages = 0;
    loop {
        let page = list_tasks(&conn, &query).unwrap();
        assert_eq!(page.total_tasks, 25);
        assert_eq!(page.next_cursor.is_some(), page.truncated);
        seen.extend(page.tasks.iter().map(|task| task.id.clone()));
        pages += 1;
        assert!(pages <= 5, "pagination must advance");
        if !page.truncated {
            break;
        }
        query.cursor = page.next_cursor;
    }
    let mut expected: Vec<TaskId> = (0..25).map(|index| seed_id(0, index)).collect();
    expected.reverse();
    assert_eq!(seen, expected, "ties break by descending Task ID");
    assert_eq!(pages, 4);

    // A cursor between two tied rows resumes strictly after it.
    let page = list_tasks(
        &conn,
        &TaskListQuery {
            limit: Some(100),
            cursor: Some(
                TaskCursor {
                    created_at_ms: 1,
                    id: seed_id(0, 10),
                }
                .encode(),
            ),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(page.total_tasks, 25);
    let ids: Vec<TaskId> = page.tasks.iter().map(|task| task.id.clone()).collect();
    assert_eq!(
        ids,
        (0..10)
            .rev()
            .map(|index| seed_id(0, index))
            .collect::<Vec<_>>()
    );
    assert!(!page.truncated);
    assert_eq!(page.next_cursor, None);

    // Past the final row the page is empty and still reports the unfiltered total.
    let page = list_tasks(
        &conn,
        &TaskListQuery {
            limit: Some(7),
            cursor: Some(
                TaskCursor {
                    created_at_ms: 1,
                    id: seed_id(0, 0),
                }
                .encode(),
            ),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(page.tasks.is_empty());
    assert_eq!(page.total_tasks, 25);
    assert!(!page.truncated);
    assert_eq!(page.next_cursor, None);
}

#[test]
fn task_list_rejects_a_present_malformed_cursor() {
    let conn = initialized_connection();
    for malformed in ["nope", "01:ABCDEFGHJKMNPQRS", "+1:ABCDEFGHJKMNPQRS"] {
        let query = TaskListQuery {
            cursor: Some(malformed.to_owned()),
            ..Default::default()
        };
        let error = list_tasks(&conn, &query).unwrap_err();
        assert!(
            matches!(
                error,
                StoreError::InvalidInput(ref message)
                    if message == "cursor is not a cursor this Hub issued"
            ),
            "{malformed:?}: {error:?}"
        );
    }
}

#[test]
fn worker_task_list_uses_its_read_boundary_and_looks_up_its_worker_once() {
    let conn = initialized_connection();
    conn.execute_batch(
        "INSERT INTO spaces (id, name, created_at_ms, updated_at_ms) \
         VALUES ('alpha', 'Alpha', 0, 0), ('beta', 'Beta', 0, 0);",
    )
    .unwrap();
    let worker = WorkerId::new("0000000000000001").unwrap();
    insert_worker(&conn, &worker);
    conn.execute(
        "INSERT INTO space_worker_grants \
         (space_id, worker_id, access_level, created_at_ms, updated_at_ms) \
         VALUES ('alpha', ?1, 'read', 0, 0)",
        params![worker.as_str()],
    )
    .unwrap();
    let general = test_id("GEN", 0);
    let alpha = test_id("APP", 0);
    let beta = test_id("BET", 0);
    let tx = conn.unchecked_transaction().unwrap();
    seed_held(&tx, &general, &general, 1, &definition("general"), 1);
    let alpha_definition = protocol::TaskDefinition {
        space_id: SpaceId::new("alpha"),
        ..definition("alpha")
    };
    seed_held(&tx, &alpha, &alpha, 1, &alpha_definition, 2);
    let beta_definition = protocol::TaskDefinition {
        space_id: SpaceId::new("beta"),
        ..definition("beta")
    };
    seed_held(&tx, &beta, &beta, 1, &beta_definition, 3);
    tx.commit().unwrap();

    let query = TaskListQuery {
        limit: Some(10),
        ..Default::default()
    };
    let (page, worker_reads) =
        count_statements_containing(&conn, "FROM workers WHERE worker_id = ?1", |conn| {
            list_tasks_for_worker(conn, &query, Some(&worker))
        })
        .unwrap();
    assert_eq!(
        worker_reads, 1,
        "the count and page statements share one Worker approval lookup"
    );
    assert_eq!(page.total_tasks, 2);
    let ids: Vec<TaskId> = page.tasks.iter().map(|task| task.id.clone()).collect();
    assert_eq!(ids, vec![alpha.clone(), general.clone()]);
    assert!(!page.truncated);
    assert_eq!(page.next_cursor, None);

    // The cursor extends the page bindings after both user and Worker filters.
    let mut query = TaskListQuery {
        status: Some(TaskStatus::Held),
        limit: Some(1),
        ..Default::default()
    };
    let first = list_tasks_for_worker(&conn, &query, Some(&worker)).unwrap();
    assert_eq!(first.tasks[0].id, alpha);
    query.cursor = first.next_cursor;
    let second = list_tasks_for_worker(&conn, &query, Some(&worker)).unwrap();
    assert_eq!(second.total_tasks, 2);
    assert_eq!(second.tasks[0].id, general);
    assert!(!second.truncated);

    // A Space outside the Worker's grants stays hidden even when named explicitly.
    let query = TaskListQuery {
        space_id: Some(SpaceId::new("beta")),
        limit: Some(10),
        ..Default::default()
    };
    let page = list_tasks_for_worker(&conn, &query, Some(&worker)).unwrap();
    assert_eq!(page.total_tasks, 0);
    assert!(page.tasks.is_empty());

    // Revocation removes both the implicit general grant and explicit grants.
    conn.execute("UPDATE workers SET revoked = 1", []).unwrap();
    let query = TaskListQuery {
        limit: Some(10),
        ..Default::default()
    };
    let page = list_tasks_for_worker(&conn, &query, Some(&worker)).unwrap();
    assert_eq!(page.total_tasks, 0);
    assert!(page.tasks.is_empty());
}
