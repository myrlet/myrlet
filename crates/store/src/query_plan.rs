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
    let mut rows = stmt.query(rusqlite::params_from_iter(values))?;
    let mut plan = Vec::new();
    while let Some(row) = rows.next()? {
        plan.push(row.get::<_, String>(3)?);
    }
    Ok(plan)
}
