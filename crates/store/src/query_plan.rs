//! Query-plan helpers for the store's performance regression tests.
//!
//! Every helper is compiled only for the store's tests or the `test-support` feature. The
//! production statements stay in their owning modules; each explain function formats the
//! same SQL so a dropped or unused index fails CI instead of silently degrading a read.

use rusqlite::Connection;

use crate::error::StoreError;

/// Run `EXPLAIN QUERY PLAN` and return the detail column of every row.
///
/// The plan does not depend on parameter values, so every placeholder is bound to `NULL`.
pub(crate) fn explain(conn: &Connection, sql: &str) -> Result<Vec<String>, StoreError> {
    let mut stmt = conn.prepare(sql)?;
    let placeholders = stmt.parameter_count();
    let values = std::iter::repeat_n(rusqlite::types::Value::Null, placeholders);
    details(&mut stmt, rusqlite::params_from_iter(values))
}

pub(crate) fn details(
    stmt: &mut rusqlite::Statement<'_>,
    params: impl rusqlite::Params,
) -> Result<Vec<String>, StoreError> {
    let rows = stmt.query_map(params, |row| row.get(3))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use protocol::{
        SpaceId, TaskArchiveFilter, TaskCursor, TaskId, TaskListQuery, TaskStatus, UsageStatsQuery,
        WorkerId,
    };
    use rusqlite::Connection;

    fn explain_text(conn: &Connection, sql: &str) -> String {
        super::explain(conn, &format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap()
            .join("\n")
    }

    fn assert_indexed_hot_path(plan: &str, expected: &str) {
        assert!(
            plan.contains(expected),
            "expected {expected} in query plan: {plan}"
        );
        assert!(!plan.contains("TEMP B-TREE"), "unexpected sort: {plan}");
        for step in plan.lines() {
            if let Some((_, scanned)) = step.split_once("SCAN ") {
                assert!(
                    scanned.contains("USING INDEX") || scanned.contains("USING COVERING INDEX"),
                    "unintended full-table scan: {plan}"
                );
            }
        }
    }

    fn assert_grouped_indexed_hot_path(plan: &str, expected: &str) {
        assert!(
            plan.contains(expected),
            "expected {expected} in grouped query plan: {plan}"
        );
        for step in plan.lines() {
            if step.contains("TEMP B-TREE") {
                assert!(
                    step.contains("TEMP B-TREE FOR GROUP BY"),
                    "unexpected temporary sort: {plan}"
                );
            }
            if let Some((_, scanned)) = step.split_once("SCAN ") {
                assert!(
                    scanned.contains("USING INDEX") || scanned.contains("USING COVERING INDEX"),
                    "unintended full-table scan: {plan}"
                );
            }
        }
    }

    #[test]
    fn prometheus_rounds_query_uses_the_covering_usage_index_without_a_table_scan() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();

        let plan = crate::stats::explain_prometheus_rounds(&conn)
            .unwrap()
            .join("\n");
        assert_indexed_hot_path(&plan, "USING COVERING INDEX idx_task_rounds_usage");
        assert!(
            !plan
                .lines()
                .any(|line| line.trim_end().ends_with("SCAN task_rounds")),
            "the Prometheus aggregate must not read the full task_rounds table: {plan}"
        );
    }

    #[test]
    fn hot_read_queries_use_indexes_without_unintended_scans_or_sorts() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();

        let snapshot = crate::task_row::explain_all_task_rows(&conn)
            .unwrap()
            .join("\n");
        assert_indexed_hot_path(&snapshot, "idx_tasks_created");

        let parent = TaskId::new("0000000000000001").unwrap();
        let owner = WorkerId::new("0000000000000001").unwrap();
        let cursor = TaskCursor {
            created_at_ms: 1,
            id: parent.clone(),
        }
        .encode();
        for (query, expected) in [
            (TaskListQuery::default(), "idx_tasks_created"),
            (
                TaskListQuery {
                    parent_task_id: Some(parent.clone()),
                    ..Default::default()
                },
                "idx_tasks_parent_created",
            ),
            (
                TaskListQuery {
                    parent_task_id: Some(parent),
                    cursor: Some(cursor.clone()),
                    ..Default::default()
                },
                "idx_tasks_parent_created",
            ),
            (
                TaskListQuery {
                    owner_worker_id: Some(owner.clone()),
                    ..Default::default()
                },
                "idx_tasks_owner_created",
            ),
            (
                TaskListQuery {
                    owner_worker_id: Some(owner.clone()),
                    cursor: Some(cursor),
                    ..Default::default()
                },
                "idx_tasks_owner_created",
            ),
            (
                TaskListQuery {
                    claimed_worker_id: Some(owner),
                    ..Default::default()
                },
                "idx_tasks_created",
            ),
            (
                TaskListQuery {
                    archived: TaskArchiveFilter::Exclude,
                    ..Default::default()
                },
                "idx_tasks_unarchived_created",
            ),
            (
                TaskListQuery {
                    archived: TaskArchiveFilter::Only,
                    ..Default::default()
                },
                "idx_tasks_archived_created",
            ),
            (
                TaskListQuery {
                    space_id: Some(SpaceId::new("general")),
                    ..Default::default()
                },
                "idx_tasks_space_created",
            ),
            (
                TaskListQuery {
                    status: Some(TaskStatus::Queued),
                    ..Default::default()
                },
                "idx_tasks_status_created_id",
            ),
        ] {
            let plan = crate::reads::explain_task_list(&conn, &query)
                .unwrap()
                .join("\n");
            assert_indexed_hot_path(&plan, expected);
        }

        for with_cursor in [false, true] {
            let space_plan = explain_text(
                &conn,
                &crate::inbox::message_page_sql(crate::chat::SPACE_MESSAGE_FILTER, with_cursor),
            );
            assert_indexed_hot_path(&space_plan, "idx_messages_space");

            let inbox_plan = explain_text(
                &conn,
                &crate::inbox::message_page_sql(crate::inbox::INBOX_MESSAGE_FILTER, with_cursor),
            );
            assert_indexed_hot_path(&inbox_plan, "idx_messages_inbox");
        }

        let activity = explain_text(&conn, crate::activity::ACTIVITY_PAGE_SQL);
        assert_indexed_hot_path(&activity, "SEARCH task_activity USING");

        let default_filter = crate::usage_stats::usage_stats_filter(&UsageStatsQuery::default());
        assert!(explain_text(
            &conn,
            &crate::usage_stats::usage_stats_task_sql(default_filter)
        )
        .contains("SCAN t USING COVERING INDEX idx_tasks_status_created_id"));
        for sql in [
            crate::usage_stats::usage_stats_round_sql(default_filter),
            crate::usage_stats::usage_stats_duration_sql(default_filter),
        ] {
            assert!(explain_text(&conn, &sql).contains("SCAN r"));
        }

        for (query, task_expected, round_expected) in [
            (
                UsageStatsQuery {
                    space_id: Some(SpaceId::new("general")),
                    ..Default::default()
                },
                "idx_tasks_space_created",
                "idx_tasks_space_created",
            ),
            (
                UsageStatsQuery {
                    since_ms: Some(1),
                    ..Default::default()
                },
                "idx_tasks_status_created_id",
                "idx_tasks_created",
            ),
            (
                UsageStatsQuery {
                    space_id: Some(SpaceId::new("general")),
                    since_ms: Some(1),
                },
                "idx_tasks_space_created",
                "idx_tasks_space_created",
            ),
        ] {
            let filter = crate::usage_stats::usage_stats_filter(&query);
            let task_plan = explain_text(&conn, &crate::usage_stats::usage_stats_task_sql(filter));
            assert_grouped_indexed_hot_path(&task_plan, task_expected);
            let round_plan =
                explain_text(&conn, &crate::usage_stats::usage_stats_round_sql(filter));
            assert_grouped_indexed_hot_path(&round_plan, round_expected);
            let duration_plan =
                explain_text(&conn, &crate::usage_stats::usage_stats_duration_sql(filter));
            assert_indexed_hot_path(&duration_plan, round_expected);
        }

        let rounds = explain_text(&conn, &crate::rounds::round_page_sql());
        assert_indexed_hot_path(&rounds, "SEARCH task_rounds USING");
    }
}
