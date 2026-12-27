//! Filtered Task list queries and their keyset continuation.

use rusqlite::types::Value;
use rusqlite::Connection;

use protocol::{TaskArchiveFilter, TaskCursor, TaskListQuery, WorkerId};

use crate::error::StoreError;
use crate::grants;
use crate::task_row::{summary_row, summary_select, TaskRow};

/// The cursor continuation, applied only to the list page and never to the count.
/// A row-value bound lets SQLite seek both sort keys rather than filter a scanned prefix.
const CURSOR_CLAUSE: &str = "(t.created_at_ms, t.id) < (?, ?)";

/// Optional user filters over the `tasks` alias `t`, as clauses with their bound values.
///
/// The archive filter defaults to `include`, which adds no predicate. A Worker-scoped
/// read adds the Space read predicate after the user filters, binding its two positional
/// values in the same order. The cursor is not part of this base: `totalTasks` counts
/// every Task matching these filters and must not shrink as paging advances, so only the
/// list page appends the continuation and its values.
fn base_filter(
    conn: &Connection,
    query: &TaskListQuery,
    worker: Option<&WorkerId>,
) -> Result<(Vec<String>, Vec<Value>), StoreError> {
    let mut clauses = Vec::new();
    let mut values = Vec::new();
    if let Some(status) = query.status {
        clauses.push("t.status = ?".to_string());
        values.push(Value::Text(status.as_str().to_owned()));
    }
    if let Some(parent) = &query.parent_task_id {
        clauses.push("t.parent_task_id = ?".to_string());
        values.push(Value::Text(parent.as_str().to_owned()));
    }
    if let Some(space_id) = &query.space_id {
        clauses.push("t.space_id = ?".to_string());
        values.push(Value::Text(space_id.as_str().to_owned()));
    }
    if let Some(worker) = &query.claimed_worker_id {
        clauses.push(
            "EXISTS (SELECT 1 FROM task_claims c WHERE c.task_id = t.id AND c.worker_id = ?)"
                .to_string(),
        );
        values.push(Value::Text(worker.as_str().to_owned()));
    }
    if let Some(worker) = &query.owner_worker_id {
        clauses.push("t.owner_worker_id = ?".to_string());
        values.push(Value::Text(worker.as_str().to_owned()));
    }
    match query.archived {
        TaskArchiveFilter::Include => {}
        TaskArchiveFilter::Exclude => clauses.push("t.archived_at_ms IS NULL".to_string()),
        TaskArchiveFilter::Only => clauses.push("t.archived_at_ms IS NOT NULL".to_string()),
    }
    if let Some(worker) = worker {
        let approved = grants::is_approved(conn, worker)?;
        clauses.push(grants::readable_clause("t.space_id"));
        values.push(Value::Integer(i64::from(approved)));
        values.push(Value::Text(worker.as_str().to_owned()));
    }
    Ok((clauses, values))
}

/// The `WHERE` clause for `clauses`; `""` when nothing filters.
fn where_clause(clauses: &[String]) -> String {
    if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    }
}

/// Filtered, keyset-paginated Task rows plus whether more matches remain.
#[cfg(any(test, feature = "test-support"))]
pub fn list_filtered_task_rows(
    conn: &Connection,
    query: &TaskListQuery,
) -> Result<(Vec<TaskRow>, bool), StoreError> {
    list_filtered_task_rows_for(conn, query, None)
}

/// Filtered, keyset-paginated Task rows for one Worker's Space read boundary.
pub fn list_filtered_task_rows_for(
    conn: &Connection,
    query: &TaskListQuery,
    worker: Option<&WorkerId>,
) -> Result<(Vec<TaskRow>, bool), StoreError> {
    let limit = query.limit.unwrap_or(usize::MAX);
    let (sql, values) = page_query(conn, query, worker)?;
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
fn page_query(
    conn: &Connection,
    query: &TaskListQuery,
    worker: Option<&WorkerId>,
) -> Result<(String, Vec<Value>), StoreError> {
    let (mut clauses, mut values) = base_filter(conn, query, worker)?;
    if let Some(cursor) = query.cursor.as_deref().and_then(TaskCursor::decode) {
        clauses.push(CURSOR_CLAUSE.to_string());
        values.push(cursor.created_at_ms.into());
        values.push(Value::Text(cursor.id.as_str().to_owned()));
    }
    values.push(
        i64::try_from(query.limit.unwrap_or(usize::MAX).saturating_add(1))
            .unwrap_or(i64::MAX)
            .into(),
    );
    let sql = format!(
        "{}{} ORDER BY t.created_at_ms DESC, t.id DESC LIMIT ?",
        summary_select(),
        where_clause(&clauses)
    );
    Ok((sql, values))
}

/// `EXPLAIN QUERY PLAN` for the unfiltered global Task List, the Snapshot read shape.
///
/// Test-only performance guard: the plan must use `idx_tasks_created` for its exact
/// `(created_at_ms DESC, id DESC)` order instead of scanning and sorting every Task.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_global_task_list(conn: &Connection) -> Result<Vec<String>, StoreError> {
    explain_task_list(conn, &TaskListQuery::default())
}

#[cfg(any(test, feature = "test-support"))]
pub fn explain_task_list(
    conn: &Connection,
    query: &TaskListQuery,
) -> Result<Vec<String>, StoreError> {
    let (sql, _) = page_query(conn, query, None)?;
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {sql}"))
}

/// Total Tasks matching the user filters within one Worker's Space read boundary.
pub fn count_filtered_tasks_for(
    conn: &Connection,
    query: &TaskListQuery,
    worker: Option<&WorkerId>,
) -> Result<u64, StoreError> {
    let (clauses, values) = base_filter(conn, query, worker)?;
    let sql = format!("SELECT COUNT(*) FROM tasks t{}", where_clause(&clauses));
    let mut stmt = conn.prepare(&sql)?;
    let total: i64 = stmt.query_row(rusqlite::params_from_iter(values), |row| row.get(0))?;
    Ok(u64::try_from(total).unwrap_or(0))
}
