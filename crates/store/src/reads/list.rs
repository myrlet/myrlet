//! Filtered Task list queries and their keyset continuation.

use rusqlite::Connection;

use protocol::{TaskArchiveFilter, TaskCursor, TaskListQuery};

use crate::error::StoreError;
use crate::task_row::{task_row, TaskRow, TASK_COLUMNS};

/// Optional user filters over the `tasks` alias `t`, plus an optional keyset continuation.
///
/// The filter predicates and the cursor continuation are kept separate: `totalTasks` counts
/// every Task matching the filters and must not shrink as paging advances, so only the list
/// query applies the cursor.
struct TaskFilter {
    predicates: Vec<(&'static str, rusqlite::types::Value)>,
    archived: TaskArchiveFilter,
    cursor: Option<TaskCursor>,
}

impl TaskFilter {
    fn from(query: &TaskListQuery) -> Self {
        let mut predicates = Vec::new();
        if let Some(status) = query.status {
            predicates.push((
                "t.status = ?",
                rusqlite::types::Value::Text(status.as_str().to_owned()),
            ));
        }
        if let Some(parent) = &query.parent_task_id {
            predicates.push((
                "t.parent_task_id = ?",
                rusqlite::types::Value::Text(parent.as_str().to_owned()),
            ));
        }
        if let Some(space_id) = &query.space_id {
            predicates.push((
                "t.space_id = ?",
                rusqlite::types::Value::Text(space_id.as_str().to_owned()),
            ));
        }
        if let Some(worker) = &query.claimed_worker_id {
            predicates.push((
                "t.claimed_worker_id = ?",
                rusqlite::types::Value::Text(worker.as_str().to_owned()),
            ));
        }
        if let Some(worker) = &query.owner_worker_id {
            predicates.push((
                "t.owner_worker_id = ?",
                rusqlite::types::Value::Text(worker.as_str().to_owned()),
            ));
        }
        Self {
            predicates,
            archived: query.archived,
            cursor: query.cursor.as_deref().and_then(TaskCursor::decode),
        }
    }

    /// The archive predicate; the default `include` adds none.
    fn archive_clause(&self) -> Option<&'static str> {
        match self.archived {
            TaskArchiveFilter::Include => None,
            TaskArchiveFilter::Exclude => Some("t.archived_at_ms IS NULL"),
            TaskArchiveFilter::Only => Some("t.archived_at_ms IS NOT NULL"),
        }
    }

    /// The user-filter `WHERE` clause; `""` when nothing filters.
    fn filter_clause(&self) -> String {
        let mut clauses: Vec<&str> = self.predicates.iter().map(|(clause, _)| *clause).collect();
        if let Some(clause) = self.archive_clause() {
            clauses.push(clause);
        }
        if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        }
    }

    /// The cursor predicate, applied only when a page continues past the first.
    const CURSOR_CLAUSE: &'static str =
        "(t.created_at_ms < ? OR (t.created_at_ms = ? AND t.id < ?))";

    /// The list-query `WHERE` clause: the user filters **and** the cursor continuation.
    fn page_clause(&self) -> String {
        let mut clauses: Vec<&str> = self.predicates.iter().map(|(clause, _)| *clause).collect();
        if let Some(clause) = self.archive_clause() {
            clauses.push(clause);
        }
        if self.cursor.is_some() {
            clauses.push(Self::CURSOR_CLAUSE);
        }
        if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        }
    }

    /// The user-filter values, then the cursor values only when `cursor` is set, then an
    /// optional limit. Callers pass `cursor` to match the clause they used.
    fn values(&self, cursor: bool, limit: Option<usize>) -> Vec<rusqlite::types::Value> {
        let mut values: Vec<rusqlite::types::Value> = self
            .predicates
            .iter()
            .map(|(_, value)| value.clone())
            .collect();
        if cursor {
            if let Some(cursor) = &self.cursor {
                values.push(cursor.created_at_ms.into());
                values.push(cursor.created_at_ms.into());
                values.push(rusqlite::types::Value::Text(cursor.id.as_str().to_owned()));
            }
        }
        if let Some(limit) = limit {
            values.push(i64::try_from(limit).unwrap_or(i64::MAX).into());
        }
        values
    }
}

/// Filtered, keyset-paginated Task rows plus whether more matches remain.
pub fn list_filtered_task_rows(
    conn: &Connection,
    query: &TaskListQuery,
) -> Result<(Vec<TaskRow>, bool), StoreError> {
    let limit = query.limit.unwrap_or(usize::MAX);
    let filter = TaskFilter::from(query);
    let sql = list_sql(&filter);
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(
        rusqlite::params_from_iter(filter.values(true, Some(limit.saturating_add(1)))),
        task_row,
    )?;
    let mut tasks = Vec::new();
    for row in rows {
        tasks.push(row?);
    }
    let truncated = tasks.len() > limit;
    tasks.truncate(limit);
    Ok((tasks, truncated))
}

/// The Task List page statement: user filters plus the cursor continuation, newest first.
fn list_sql(filter: &TaskFilter) -> String {
    format!(
        "SELECT {TASK_COLUMNS} FROM tasks t{} \
         ORDER BY t.created_at_ms DESC, t.id DESC LIMIT ?",
        filter.page_clause()
    )
}

/// `EXPLAIN QUERY PLAN` for the unfiltered global Task List, the Snapshot read shape.
///
/// Test-only performance guard: the plan must use `idx_tasks_created` for its exact
/// `(created_at_ms DESC, id DESC)` order instead of scanning and sorting every Task.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_global_task_list(conn: &Connection) -> Result<Vec<String>, StoreError> {
    let filter = TaskFilter::from(&TaskListQuery::default());
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {}", list_sql(&filter)))
}

/// Total Tasks matching the user filters, ignoring both the cursor and the page bound.
pub fn count_filtered_tasks(conn: &Connection, query: &TaskListQuery) -> Result<u64, StoreError> {
    let filter = TaskFilter::from(query);
    let sql = format!("SELECT COUNT(*) FROM tasks t{}", filter.filter_clause());
    let mut stmt = conn.prepare(&sql)?;
    let total: i64 = stmt.query_row(
        rusqlite::params_from_iter(filter.values(false, None)),
        |row| row.get(0),
    )?;
    Ok(u64::try_from(total).unwrap_or(0))
}
