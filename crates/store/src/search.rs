//! Read-only FTS5 full-text search over Tasks, Space Chat messages, and Coordinator
//! Documents. Results follow the caller's existing Space read visibility and Coordinator
//! Document tier rules.

use rusqlite::{params_from_iter, types::Value, Connection};

use protocol::{
    SearchKind, SearchResponse, SearchResult, SpaceAccessLevel, SpaceId, WorkerId,
    MAX_SEARCH_LIMIT, MAX_SEARCH_QUERY_BYTES,
};

use crate::access::Coordinator;
use crate::error::StoreError;

/// One validated search request.
pub struct SearchRequest {
    pub query: String,
    pub space_id: Option<SpaceId>,
    pub kind: Option<SearchKind>,
    pub limit: usize,
}

const SNIPPET_OPEN: &str = "<mark>";
const SNIPPET_CLOSE: &str = "</mark>";
const SNIPPET_ELLIPSIS: &str = "…";
const SNIPPET_TOKENS: i64 = 12;

/// Build a safe FTS5 MATCH expression: each whitespace-separated term is a quoted string,
/// and all terms must match. Quoting prevents caller punctuation from acting as FTS5 syntax.
fn match_expression(raw: &str) -> Result<String, StoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(StoreError::invalid("search query must not be blank"));
    }
    if trimmed.len() > MAX_SEARCH_QUERY_BYTES {
        return Err(StoreError::invalid(format!(
            "search query is {} bytes, exceeding the {MAX_SEARCH_QUERY_BYTES}-byte limit",
            trimmed.len()
        )));
    }
    if trimmed.contains('\0') {
        return Err(StoreError::invalid("search query must not contain NUL"));
    }
    let terms = trimmed
        .split_whitespace()
        .map(|token| format!("\"{}\"", token.replace('"', "\"\"")))
        .collect::<Vec<_>>();
    Ok(terms.join(" "))
}

fn push_snippet_args(values: &mut Vec<Value>) {
    values.push(Value::Text(SNIPPET_OPEN.to_owned()));
    values.push(Value::Text(SNIPPET_CLOSE.to_owned()));
    values.push(Value::Text(SNIPPET_ELLIPSIS.to_owned()));
    values.push(Value::Integer(SNIPPET_TOKENS));
}

/// Restrict rows to the Worker's readable Spaces, optionally keeping its own claimed Task.
fn push_worker_visibility(
    conn: &Connection,
    worker: Option<&WorkerId>,
    space_expr: &str,
    claim_clause: Option<&str>,
    sql: &mut String,
    values: &mut Vec<Value>,
) -> Result<(), StoreError> {
    let Some(worker_id) = worker else {
        return Ok(());
    };
    let approved_flag = crate::grants::is_approved(conn, worker_id)?;
    let approved = i64::from(approved_flag);
    let readable = crate::grants::readable_clause(space_expr);
    sql.push_str(" AND (");
    let claim_clause = claim_clause.filter(|_| approved_flag);
    if let Some(claim_clause) = claim_clause {
        sql.push_str(claim_clause);
        sql.push_str(" OR ");
    }
    sql.push_str(&readable);
    sql.push(')');
    if claim_clause.is_some() {
        values.push(Value::Text(worker_id.as_str().to_owned()));
    }
    values.push(Value::Integer(approved));
    values.push(Value::Text(worker_id.as_str().to_owned()));
    Ok(())
}

type RankedHit = (f64, SearchResult);

fn search_tasks(
    conn: &Connection,
    match_query: &str,
    space_id: Option<&SpaceId>,
    worker: Option<&WorkerId>,
    limit: usize,
) -> Result<Vec<RankedHit>, StoreError> {
    // Global callers may rank by FTS5 bm25; a Worker's ordering must depend only on its
    // visible rows so unreadable Spaces cannot influence ordering or limit truncation.
    let (rank_expr, order_by) = if worker.is_none() {
        (
            "bm25(task_search)",
            " ORDER BY bm25(task_search) ASC, t.updated_at_ms DESC, t.id ASC LIMIT ?",
        )
    } else {
        ("0.0", " ORDER BY t.updated_at_ms DESC, t.id ASC LIMIT ?")
    };
    let mut sql = format!(
        "SELECT t.id, t.space_id, t.updated_at_ms, \
         snippet(task_search, -1, ?, ?, ?, ?), {rank_expr} \
         FROM task_search JOIN tasks t ON t.rowid = task_search.rowid \
         WHERE task_search MATCH ?"
    );
    let mut values = Vec::new();
    push_snippet_args(&mut values);
    values.push(Value::Text(match_query.to_owned()));
    if let Some(space_id) = space_id {
        sql.push_str(" AND t.space_id = ?");
        values.push(Value::Text(space_id.as_str().to_owned()));
    }
    push_worker_visibility(
        conn,
        worker,
        "t.space_id",
        Some("EXISTS (SELECT 1 FROM task_claims c WHERE c.task_id = t.id AND c.worker_id = ?)"),
        &mut sql,
        &mut values,
    )?;
    sql.push_str(order_by);
    values.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(values), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, Option<String>>(3)?.unwrap_or_default(),
            row.get::<_, f64>(4)?,
        ))
    })?;
    let mut hits = Vec::new();
    for row in rows {
        let (id, space, timestamp_ms, snippet, rank) = row?;
        hits.push((
            rank,
            SearchResult {
                kind: SearchKind::Task,
                id,
                space_id: Some(SpaceId::new(space)),
                snippet,
                timestamp_ms,
            },
        ));
    }
    Ok(hits)
}

fn search_messages(
    conn: &Connection,
    match_query: &str,
    space_id: Option<&SpaceId>,
    worker: Option<&WorkerId>,
    limit: usize,
) -> Result<Vec<RankedHit>, StoreError> {
    let (rank_expr, order_by) = if worker.is_none() {
        (
            "bm25(message_search)",
            " ORDER BY bm25(message_search) ASC, m.created_at_ms DESC, m.id ASC LIMIT ?",
        )
    } else {
        ("0.0", " ORDER BY m.created_at_ms DESC, m.id ASC LIMIT ?")
    };
    let mut sql = format!(
        "SELECT m.id, m.space_id, m.created_at_ms, \
         snippet(message_search, 0, ?, ?, ?, ?), {rank_expr} \
         FROM message_search JOIN messages m ON m.rowid = message_search.rowid \
         WHERE message_search MATCH ? AND m.visibility = 'space'"
    );
    let mut values = Vec::new();
    push_snippet_args(&mut values);
    values.push(Value::Text(match_query.to_owned()));
    if let Some(space_id) = space_id {
        sql.push_str(" AND m.space_id = ?");
        values.push(Value::Text(space_id.as_str().to_owned()));
    }
    push_worker_visibility(conn, worker, "m.space_id", None, &mut sql, &mut values)?;
    sql.push_str(order_by);
    values.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(values), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, Option<String>>(3)?.unwrap_or_default(),
            row.get::<_, f64>(4)?,
        ))
    })?;
    let mut hits = Vec::new();
    for row in rows {
        let (id, space, timestamp_ms, snippet, rank) = row?;
        hits.push((
            rank,
            SearchResult {
                kind: SearchKind::Message,
                id,
                space_id: Some(SpaceId::new(space)),
                snippet,
                timestamp_ms,
            },
        ));
    }
    Ok(hits)
}

fn search_documents(
    conn: &Connection,
    match_query: &str,
    space_id: Option<&SpaceId>,
    limit: usize,
) -> Result<Vec<RankedHit>, StoreError> {
    let mut sql = String::from(
        "SELECT d.id, d.space_id, d.updated_at_ms, \
         snippet(document_search, 0, ?, ?, ?, ?), bm25(document_search) \
         FROM document_search JOIN documents d ON d.rowid = document_search.rowid \
         WHERE document_search MATCH ?",
    );
    let mut values = Vec::new();
    push_snippet_args(&mut values);
    values.push(Value::Text(match_query.to_owned()));
    if let Some(space_id) = space_id {
        sql.push_str(" AND d.space_id = ?");
        values.push(Value::Text(space_id.as_str().to_owned()));
    }
    sql.push_str(" ORDER BY bm25(document_search) ASC, d.updated_at_ms DESC, d.id ASC LIMIT ?");
    values.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(values), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, Option<String>>(3)?.unwrap_or_default(),
            row.get::<_, f64>(4)?,
        ))
    })?;
    let mut hits = Vec::new();
    for row in rows {
        let (id, space, timestamp_ms, snippet, rank) = row?;
        hits.push((
            rank,
            SearchResult {
                kind: SearchKind::Doc,
                id,
                space_id: space.map(SpaceId::new),
                snippet,
                timestamp_ms,
            },
        ));
    }
    Ok(hits)
}

/// Search indexed Tasks, Space Chat messages, and Coordinator Documents.
///
/// A Worker sees only Tasks it may read (readable Space or its own claim), only messages in
/// readable Spaces, and no Coordinator Documents. Admin and Owner-tier Workers search every
/// Task, Space Chat message, and Document. Global callers rank by FTS5 `bm25`; a Worker's
/// deterministic timestamp/ID ordering depends only on its visible rows, so unreadable Spaces
/// cannot affect its result ordering or limit truncation.
pub fn search(
    conn: &Connection,
    caller: &Coordinator,
    request: &SearchRequest,
) -> Result<SearchResponse, StoreError> {
    if !(1..=MAX_SEARCH_LIMIT).contains(&request.limit) {
        return Err(StoreError::invalid(format!(
            "search limit must be between 1 and {MAX_SEARCH_LIMIT}"
        )));
    }
    let match_query = match_expression(&request.query)?;
    let verified = caller.verified_worker(conn)?;
    let worker = verified
        .as_ref()
        .filter(|(_, tier)| !tier.is_global())
        .map(|(worker_id, _)| *worker_id);
    if request.kind == Some(SearchKind::Doc) && worker.is_some() {
        return Err(StoreError::Forbidden);
    }
    if let Some(space_id) = &request.space_id {
        crate::space::get_space(conn, space_id)?;
        if let Some(worker_id) = worker {
            if !crate::grants::has_access(conn, worker_id, space_id, SpaceAccessLevel::Read)? {
                return Err(StoreError::NotFound);
            }
        }
    }

    let mut hits = Vec::new();
    if matches!(request.kind, None | Some(SearchKind::Task)) {
        hits.extend(search_tasks(
            conn,
            &match_query,
            request.space_id.as_ref(),
            worker,
            request.limit,
        )?);
    }
    if matches!(request.kind, None | Some(SearchKind::Message)) {
        hits.extend(search_messages(
            conn,
            &match_query,
            request.space_id.as_ref(),
            worker,
            request.limit,
        )?);
    }
    if worker.is_none() && matches!(request.kind, None | Some(SearchKind::Doc)) {
        hits.extend(search_documents(
            conn,
            &match_query,
            request.space_id.as_ref(),
            request.limit,
        )?);
    }
    if worker.is_none() {
        hits.sort_by(|left, right| {
            left.0
                .total_cmp(&right.0)
                .then_with(|| right.1.timestamp_ms.cmp(&left.1.timestamp_ms))
                .then_with(|| left.1.id.cmp(&right.1.id))
                .then_with(|| left.1.kind.as_str().cmp(right.1.kind.as_str()))
        });
    } else {
        hits.sort_by(|left, right| {
            right
                .1
                .timestamp_ms
                .cmp(&left.1.timestamp_ms)
                .then_with(|| left.1.id.cmp(&right.1.id))
                .then_with(|| left.1.kind.as_str().cmp(right.1.kind.as_str()))
        });
    }
    hits.truncate(request.limit);
    Ok(SearchResponse {
        results: hits.into_iter().map(|(_, result)| result).collect(),
    })
}
