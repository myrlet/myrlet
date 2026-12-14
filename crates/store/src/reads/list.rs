//! Filtered Task list queries and their keyset continuation.

use rusqlite::types::Value;
use rusqlite::Connection;

use protocol::{TaskArchiveFilter, TaskCursor, TaskListQuery};

use crate::error::StoreError;
use crate::task_row::{summary_row, TaskRow, CLAIM_SUMMARY_COLUMNS, TASK_SUMMARY_COLUMNS};

/// The cursor continuation, applied only to the list page and never to the count.
const CURSOR_CLAUSE: &str = "(t.created_at_ms < ? OR (t.created_at_ms = ? AND t.id < ?))";

/// Optional user filters over the `tasks` alias `t`, as clauses with their bound values.
///
/// The archive filter defaults to `include`, which adds no predicate. The cursor is not part
/// of this base: `totalTasks` counts every Task matching these filters and must not shrink as
/// paging advances, so only the list page appends the continuation and its values.
fn base_filter(query: &TaskListQuery) -> (Vec<&'static str>, Vec<Value>) {
    let mut clauses = Vec::new();
    let mut values = Vec::new();
    if let Some(status) = query.status {
        clauses.push("t.status = ?");
        values.push(Value::Text(status.as_str().to_owned()));
    }
    if let Some(parent) = &query.parent_task_id {
        clauses.push("t.parent_task_id = ?");
        values.push(Value::Text(parent.as_str().to_owned()));
    }
    if let Some(space_id) = &query.space_id {
        clauses.push("t.space_id = ?");
        values.push(Value::Text(space_id.as_str().to_owned()));
    }
    if let Some(worker) = &query.claimed_worker_id {
        clauses.push(
            "EXISTS (SELECT 1 FROM task_claims c WHERE c.task_id = t.id AND c.worker_id = ?)",
        );
        values.push(Value::Text(worker.as_str().to_owned()));
    }
    if let Some(worker) = &query.owner_worker_id {
        clauses.push("t.owner_worker_id = ?");
        values.push(Value::Text(worker.as_str().to_owned()));
    }
    match query.archived {
        TaskArchiveFilter::Include => {}
        TaskArchiveFilter::Exclude => clauses.push("t.archived_at_ms IS NULL"),
        TaskArchiveFilter::Only => clauses.push("t.archived_at_ms IS NOT NULL"),
    }
    (clauses, values)
}

/// The `WHERE` clause for `clauses`; `""` when nothing filters.
fn where_clause(clauses: &[&str]) -> String {
    if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    }
}

/// Filtered, keyset-paginated Task rows plus whether more matches remain.
pub fn list_filtered_task_rows(
    conn: &Connection,
    query: &TaskListQuery,
) -> Result<(Vec<TaskRow>, bool), StoreError> {
    let limit = query.limit.unwrap_or(usize::MAX);
    let (mut clauses, mut values) = base_filter(query);
    if let Some(cursor) = query.cursor.as_deref().and_then(TaskCursor::decode) {
        clauses.push(CURSOR_CLAUSE);
        values.push(cursor.created_at_ms.into());
        values.push(cursor.created_at_ms.into());
        values.push(Value::Text(cursor.id.as_str().to_owned()));
    }
    values.push(
        i64::try_from(limit.saturating_add(1))
            .unwrap_or(i64::MAX)
            .into(),
    );
    let sql = list_sql(&clauses);
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(values), summary_row)?;
    let mut tasks = Vec::new();
    for row in rows {
        tasks.push(row?);
    }
    let truncated = tasks.len() > limit;
    tasks.truncate(limit);
    Ok((tasks, truncated))
}

/// The Task List page statement: user filters plus the cursor continuation, newest first.
fn list_sql(clauses: &[&str]) -> String {
    format!(
        "SELECT {TASK_SUMMARY_COLUMNS}, {CLAIM_SUMMARY_COLUMNS} FROM tasks t \
         LEFT JOIN task_claims c ON c.task_id = t.id{} \
         ORDER BY t.created_at_ms DESC, t.id DESC LIMIT ?",
        where_clause(clauses)
    )
}

/// `EXPLAIN QUERY PLAN` for the unfiltered global Task List, the Snapshot read shape.
///
/// Test-only performance guard: the plan must use `idx_tasks_created` for its exact
/// `(created_at_ms DESC, id DESC)` order instead of scanning and sorting every Task.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_global_task_list(conn: &Connection) -> Result<Vec<String>, StoreError> {
    let (clauses, _) = base_filter(&TaskListQuery::default());
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {}", list_sql(&clauses)))
}

/// Total Tasks matching the user filters, ignoring both the cursor and the page bound.
pub fn count_filtered_tasks(conn: &Connection, query: &TaskListQuery) -> Result<u64, StoreError> {
    let (clauses, values) = base_filter(query);
    let sql = format!("SELECT COUNT(*) FROM tasks t{}", where_clause(&clauses));
    let mut stmt = conn.prepare(&sql)?;
    let total: i64 = stmt.query_row(rusqlite::params_from_iter(values), |row| row.get(0))?;
    Ok(u64::try_from(total).unwrap_or(0))
}
