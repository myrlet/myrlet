//! Optional indexed Task list benchmark.
use protocol::TaskListQuery;
use std::time::Instant;
use store::test_support::in_memory_connection;
const T0: i64 = 1_764_070_000_000;
fn average_ms(samples: usize, mut run: impl FnMut()) -> f64 {
    run(); // warm the page cache
    let started = Instant::now();
    for _ in 0..samples {
        run();
    }
    started.elapsed().as_secs_f64() * 1000.0 / samples as f64
}

#[test]
#[ignore = "performance benchmark; run with --ignored --nocapture"]
fn global_task_list_at_100k_rows() {
    const ROWS: usize = 100_000;
    const SAMPLES: usize = 10;

    let conn = in_memory_connection().unwrap();
    {
        let tx = conn.unchecked_transaction().unwrap();
        {
            let mut insert = tx
                .prepare(
                    "INSERT INTO tasks (id, root_task_id, depth, space_id, title, \
                     definition_json, status, created_at_ms, updated_at_ms) \
                     VALUES (?1, ?1, 1, 'general', 't', '{}', 'queued', ?2, ?2)",
                )
                .unwrap();
            for index in 0..ROWS {
                insert
                    .execute(rusqlite::params![
                        format!("task_{index:08}"),
                        T0 + index as i64
                    ])
                    .unwrap();
            }
        }
        tx.commit().unwrap();
    }

    let query = TaskListQuery {
        limit: Some(500),
        ..Default::default()
    };
    let plan_with = store::reads::explain_global_task_list(&conn)
        .unwrap()
        .join("\n");
    let with_index_ms = average_ms(SAMPLES, || {
        let (rows, _) = store::reads::list_filtered_task_rows(&conn, &query).unwrap();
        assert_eq!(rows.len(), 500);
    });

    conn.execute_batch("DROP INDEX idx_tasks_created").unwrap();
    let plan_without = store::reads::explain_global_task_list(&conn)
        .unwrap()
        .join("\n");
    let without_index_ms = average_ms(SAMPLES, || {
        let (rows, _) = store::reads::list_filtered_task_rows(&conn, &query).unwrap();
        assert_eq!(rows.len(), 500);
    });
    conn.execute_batch("CREATE INDEX idx_tasks_created ON tasks(created_at_ms, id)")
        .unwrap();

    let (rows, truncated) = store::reads::list_filtered_task_rows(&conn, &query).unwrap();
    println!(
        "global Task List: {ROWS} tasks, page {}, {SAMPLES} samples",
        rows.len()
    );
    println!("  with idx_tasks_created:    {with_index_ms:.3} ms/query");
    println!("  plan: {plan_with}");
    println!("  without idx_tasks_created: {without_index_ms:.3} ms/query");
    println!("  plan: {plan_without}");
    println!("  truncated={truncated}");
}
