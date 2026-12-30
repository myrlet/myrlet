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

/// A Worker's resolved Space read boundary, computed once for one list request.
///
/// `approved` is the implicit `general` grant; the readable-Space predicate itself stays in
/// [`grants::readable_clause`] as the single expression of the boundary.
struct WorkerScope<'a> {
    worker: &'a WorkerId,
    approved: bool,
}

impl<'a> WorkerScope<'a> {
    fn resolve(
        conn: &Connection,
        worker: Option<&'a WorkerId>,
    ) -> Result<Option<Self>, StoreError> {
        worker
            .map(|worker| {
                Ok(Self {
                    worker,
                    approved: grants::is_approved(conn, worker)?,
                })
            })
            .transpose()
    }
}

/// Optional user filters over the `tasks` alias `t`, as clauses with their bound values.
///
/// The archive filter defaults to `include`, which adds no predicate. A Worker-scoped
/// read adds the Space read predicate after the user filters, binding its two positional
/// values in the same order. The cursor is not part of this base: `totalTasks` counts
/// every Task matching these filters and must not shrink as paging advances, so only the
/// list page appends the continuation and its values.
fn base_filter(
    query: &TaskListQuery,
    scope: Option<&WorkerScope<'_>>,
) -> (Vec<String>, Vec<Value>) {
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
    if let Some(scope) = scope {
        clauses.push(grants::readable_clause("t.space_id"));
        values.push(Value::Integer(i64::from(scope.approved)));
        values.push(Value::Text(scope.worker.as_str().to_owned()));
    }
    (clauses, values)
}

/// The `WHERE` clause for `clauses`; `""` when nothing filters.
fn where_clause(clauses: &[String]) -> String {
    if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    }
}

/// Filtered Task rows plus whether more matches remain, for the global list shape.
#[cfg(any(test, feature = "test-support"))]
pub fn list_filtered_task_rows(
    conn: &Connection,
    query: &TaskListQuery,
) -> Result<(Vec<TaskRow>, bool), StoreError> {
    page_rows(conn, query, base_filter(query, None))
}

/// Total matching Tasks and the bounded Task List page from one resolved Worker scope.
///
/// Both statements reuse the same `base_filter` result and Worker approval lookup, so a
/// Worker-scoped list request does not look up its Worker twice.
pub(super) fn list_and_count(
    conn: &Connection,
    query: &TaskListQuery,
    worker: Option<&WorkerId>,
) -> Result<(u64, Vec<TaskRow>, bool), StoreError> {
    let scope = WorkerScope::resolve(conn, worker)?;
    let (clauses, values) = base_filter(query, scope.as_ref());
    let total: i64 = conn.query_row(
        &count_query(&clauses),
        rusqlite::params_from_iter(&values),
        |row| row.get(0),
    )?;
    let total_tasks = u64::try_from(total).unwrap_or(0);
    let (rows, truncated) = page_rows(conn, query, (clauses, values))?;
    Ok((total_tasks, rows, truncated))
}

/// The filtered page rows and truncation flag for one resolved scope.
fn page_rows(
    conn: &Connection,
    query: &TaskListQuery,
    filter: (Vec<String>, Vec<Value>),
) -> Result<(Vec<TaskRow>, bool), StoreError> {
    let limit = query.limit.unwrap_or(usize::MAX);
    let (sql, values) = page_query(query, filter)?;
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

/// The count statement: the same filters as the page, without cursor or limit.
fn count_query(clauses: &[String]) -> String {
    format!("SELECT COUNT(*) FROM tasks t{}", where_clause(clauses))
}

/// The Task List page statement: user filters plus the cursor continuation, newest first.
fn page_query(
    query: &TaskListQuery,
    (mut clauses, mut values): (Vec<String>, Vec<Value>),
) -> Result<(String, Vec<Value>), StoreError> {
    if let Some(raw) = query.cursor.as_deref() {
        let cursor = TaskCursor::decode(raw)
            .ok_or_else(|| StoreError::invalid("cursor is not a cursor this Hub issued"))?;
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
    let (sql, _) = page_query(query, base_filter(query, None))?;
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {sql}"))
}

/// `EXPLAIN QUERY PLAN` for a Worker-scoped Task List page, including its read predicate.
#[cfg(test)]
pub(super) fn explain_task_list_for_worker(
    conn: &Connection,
    query: &TaskListQuery,
    worker: &WorkerId,
) -> Result<Vec<String>, StoreError> {
    let scope = WorkerScope::resolve(conn, Some(worker))?;
    let (sql, _) = page_query(query, base_filter(query, scope.as_ref()))?;
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {sql}"))
}

/// `EXPLAIN QUERY PLAN` for the Task List count statement.
#[cfg(test)]
pub(super) fn explain_task_count(
    conn: &Connection,
    query: &TaskListQuery,
) -> Result<Vec<String>, StoreError> {
    let (clauses, _) = base_filter(query, None);
    let sql = count_query(&clauses);
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {sql}"))
}
