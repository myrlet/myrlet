use super::*;

/// The wakeup scan pages through every queued Task exactly once in claim order, even when
/// all Tasks share one `created_at_ms`, and reports the end of the queue.
#[test]
fn queued_scan_pages_every_task_once_in_keyset_order() {
    let conn = initialized_connection();
    // 205 Tasks at the same timestamp exercise the `id` tie-break of the keyset cursor.
    seed(&conn, 0, 205, 1);

    let mut seen = Vec::new();
    let mut cursor: Option<QueuedCursor> = None;
    loop {
        let page = list_queued_tasks(&conn, cursor.as_ref(), 100).unwrap();
        seen.extend(page.tasks.iter().map(|(id, _)| id.to_string()));
        assert!(seen.len() <= 205, "the cursor must advance");
        match page.next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }

    assert_eq!(seen.len(), 205, "every queued Task is scanned once");
    let mut unique = seen.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), 205, "no Task is scanned twice");
    let mut sorted = seen.clone();
    sorted.sort_unstable();
    assert_eq!(seen, sorted, "the scan preserves keyset order");
}

/// Insert one queued Task with an explicit priority and arrival instant.
fn seed_prioritized(
    conn: &Connection,
    id: &TaskId,
    priority: protocol::TaskPriority,
    created_at_ms: i64,
) {
    let mut def = definition("prioritized");
    def.priority = priority;
    let tx = conn.unchecked_transaction().unwrap();
    seed_held(&tx, id, id, 1, &def, created_at_ms);
    let row = crate::task_row::load_task(&tx, id).unwrap();
    crate::tasks::transition_task(&tx, &row, TaskStatus::Queued, created_at_ms).unwrap();
    tx.commit().unwrap();
}

/// Queued Tasks scan and claim in `priority DESC, created_at_ms ASC, id ASC` order: high
/// before normal before low, FIFO within one priority, and a `held` high Task with an
/// unsatisfied dependency never appears.
#[test]
fn queued_scan_orders_priority_descending_then_fifo_and_skips_held() {
    use protocol::TaskPriority;
    let conn = initialized_connection();
    let low = test_id("C", 0);
    let normal_old = test_id("N", 0);
    let normal_new = test_id("N", 1);
    let high_old = test_id("H", 0);
    let high_new = test_id("H", 1);
    seed_prioritized(&conn, &low, TaskPriority::Low, 1);
    seed_prioritized(&conn, &normal_old, TaskPriority::Normal, 2);
    seed_prioritized(&conn, &high_old, TaskPriority::High, 3);
    seed_prioritized(&conn, &normal_new, TaskPriority::Normal, 4);
    seed_prioritized(&conn, &high_new, TaskPriority::High, 5);

    // A held high-priority Task whose dependency is not finished stays out of the scan.
    let blocked = test_id("B", 0);
    let mut blocked_def = definition("blocked");
    blocked_def.priority = TaskPriority::High;
    let tx = conn.unchecked_transaction().unwrap();
    seed_held(&tx, &blocked, &blocked, 1, &blocked_def, 0);
    crate::tasks::insert_task_dependencies(
        &tx,
        &blocked,
        &[protocol::Dependency::finished(low.clone())],
    )
    .unwrap();
    tx.commit().unwrap();

    let expected = vec![
        high_old.clone(),
        high_new.clone(),
        normal_old.clone(),
        normal_new.clone(),
        low.clone(),
    ];
    assert_eq!(
        list_queued_tasks(&conn, None, 100)
            .unwrap()
            .tasks
            .iter()
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>(),
        expected
    );
    // Paging with a bounded page preserves the same order across pages.
    let mut paged = Vec::new();
    let mut cursor: Option<QueuedCursor> = None;
    loop {
        let page = list_queued_tasks(&conn, cursor.as_ref(), 2).unwrap();
        paged.extend(page.tasks.iter().map(|(id, _)| id.clone()));
        match page.next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(paged, expected);

    let worker = WorkerId::new("0000000000000001").unwrap();
    insert_worker(&conn, &worker);
    assert_eq!(
        claimable_for_worker(&conn, &worker, Some(&inventory(&[])), 100).unwrap(),
        expected
    );
}

/// A corrupt stored Task definition is an error from the claimable scan, never a silently
/// skipped Task that could hide an older eligible one.
#[test]
fn claimable_scan_propagates_a_corrupt_definition() {
    let conn = initialized_connection();
    seed(&conn, 0, 1, 1);
    conn.execute("UPDATE tasks SET definition_json = 'not json'", [])
        .unwrap();
    let worker = protocol::WorkerId::new("0000000000000000").unwrap();
    insert_worker(&conn, &worker);
    let result = claimable_for_worker(&conn, &worker, Some(&inventory(&[])), 10);
    assert!(
        matches!(result, Err(StoreError::Json(_))),
        "a corrupt definition propagates instead of being skipped: {result:?}"
    );
}

#[test]
fn claim_scan_statement_count_does_not_grow_with_distinct_spaces() {
    let conn = initialized_connection();
    let worker = WorkerId::new("0000000000000001").unwrap();
    conn.execute(
        "INSERT INTO workers (worker_id, token_sha256, approval, created_at_ms)
         VALUES (?1, 'x', 'approved', 0)",
        [worker.as_str()],
    )
    .unwrap();
    seed(&conn, 0, 128, 1);
    let scan = || {
        count_statements(&conn, |db| {
            claimable_for_worker(db, &worker, Some(&inventory(&[])), 200)
        })
        .unwrap()
    };
    let (general, baseline) = scan();
    assert_eq!(general.len(), 128);
    assert_eq!(baseline, 2, "one trust lookup and one queue statement");
    conn.execute_batch(
        "INSERT INTO spaces SELECT id, title, 1, 1 FROM tasks;
         UPDATE tasks SET space_id=id;
         INSERT INTO space_worker_grants
         SELECT id, '0000000000000001', CASE WHEN rowid%2=0 THEN 'collaborate' ELSE 'read' END, 1, 1
         FROM tasks WHERE rowid<=100;",
    )
    .unwrap();
    let (granted, statements) = scan();
    let expected: Vec<_> = general
        .iter()
        .take(100)
        .skip(1)
        .step_by(2)
        .cloned()
        .collect();
    assert_eq!(granted, expected);
    assert_eq!(
        statements, baseline,
        "one batch, independent of Space count"
    );
    conn.execute("UPDATE workers SET revoked=1", []).unwrap();
    assert!(scan().0.is_empty());
}

#[test]
fn claimable_pages_advance_strictly_after_the_last_returned_task() {
    let conn = initialized_connection();
    let worker = WorkerId::new("0000000000000001").unwrap();
    insert_worker(&conn, &worker);
    let low = test_id("QWE", 0);
    let high_old = test_id("HGH", 0);
    let high_new = test_id("HGH", 1);
    let normal = test_id("NRM", 0);
    seed_prioritized(&conn, &low, protocol::TaskPriority::Low, 10);
    seed_prioritized(&conn, &normal, protocol::TaskPriority::Normal, 20);
    seed_prioritized(&conn, &high_new, protocol::TaskPriority::High, 30);
    seed_prioritized(&conn, &high_old, protocol::TaskPriority::High, 30);

    let inventory = inventory(&[]);
    let mut after: Option<QueuedCursor> = None;
    let mut seen = Vec::new();
    let mut pages = 0;
    loop {
        let page =
            claimable_for_worker_page(&conn, &worker, Some(&inventory), after.as_ref(), 2).unwrap();
        seen.extend(page.tasks.iter().cloned());
        pages += 1;
        assert!(pages <= 4, "pagination must advance");
        match page.next {
            Some(cursor) => {
                assert!(!page.tasks.is_empty());
                after = Some(cursor);
            }
            None => break,
        }
    }
    assert_eq!(
        seen,
        vec![high_old, high_new, normal, low],
        "claim order is priority DESC, then created_at_ms ASC, id ASC"
    );
    assert_eq!(
        pages, 3,
        "a full final page is followed by one empty exhausted page"
    );
}

#[test]
fn queued_positions_are_deterministic_and_exclude_non_queued_tasks() {
    let conn = initialized_connection();
    let early = test_id("QP", 0);
    let later = test_id("QP", 1);
    let missing = test_id("QP", 2);
    let held = test_id("QP", 9);
    seed_prioritized(&conn, &later, protocol::TaskPriority::High, 2);
    seed_prioritized(&conn, &early, protocol::TaskPriority::Low, 1);
    let tx = conn.unchecked_transaction().unwrap();
    seed_held(&tx, &held, &held, 1, &definition("held"), 1);
    tx.commit().unwrap();

    let positions =
        queued_positions(&conn, &[missing, later.clone(), held, early.clone()]).unwrap();
    let ids: Vec<TaskId> = positions
        .iter()
        .map(|position| position.id.clone())
        .collect();
    assert_eq!(ids, vec![early.clone(), later.clone()]);
    assert_eq!(positions[0].priority_rank, 0);
    assert_eq!(positions[1].priority_rank, 2);
    assert!(queued_positions(&conn, &[]).unwrap().is_empty());
}
