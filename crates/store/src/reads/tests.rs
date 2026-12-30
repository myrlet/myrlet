//! Unit regressions for the batched Task read models.

use std::collections::HashSet;

use protocol::{
    RoleName, SpaceId, TaskCursor, TaskId, TaskListQuery, TaskStatus, TaskTreeDirection, WorkerId,
};
use rusqlite::{params, Connection};

use super::queue::queued_keyset_sql;
use super::*;
use crate::schema;
use crate::test_support::{count_statements, count_statements_containing};

fn test_id(prefix: &str, index: usize) -> TaskId {
    let width = 16 - prefix.len();
    TaskId::new(format!("{prefix}{index:0width$}")).unwrap()
}

fn seed_id(prefix: usize, index: usize) -> TaskId {
    test_id(&format!("S{prefix:02}"), index)
}

fn definition(title: &str) -> protocol::TaskDefinition {
    serde_json::from_value(serde_json::json!({ "title": title, "prompt": "p" })).unwrap()
}

fn initialized_connection() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();
    conn
}

fn seed_held(
    tx: &rusqlite::Transaction<'_>,
    id: &TaskId,
    root_task_id: &TaskId,
    depth: u8,
    definition: &protocol::TaskDefinition,
    now_ms: i64,
) {
    crate::tasks::insert_task(
        tx,
        &crate::tasks::NewTask {
            id,
            root_task_id,
            depth,
            owner_worker_id: None,
            created_by_worker_id: None,
        },
        definition,
        now_ms,
    )
    .unwrap();
}

fn seed(conn: &Connection, prefix: usize, count: usize, now_ms: i64) {
    let tx = conn.unchecked_transaction().unwrap();
    for index in 0..count {
        let id = seed_id(prefix, index);
        let definition = definition("seeded");
        seed_held(&tx, &id, &id, 1, &definition, now_ms);
        let row = crate::task_row::load_task(&tx, &id).unwrap();
        crate::tasks::transition_task(&tx, &row, TaskStatus::Queued, now_ms).unwrap();
    }
    tx.commit().unwrap();
}

fn inventory(capabilities: &[&str]) -> protocol::WorkerInventory {
    serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": capabilities,
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap()
}

fn insert_worker(conn: &Connection, worker: &WorkerId) {
    conn.execute(
        "INSERT INTO workers (worker_id, token_sha256, revoked, approval, permission_tier, created_at_ms) \
         VALUES (?1, 'x', 0, 'approved', 'worker', 0)",
        [worker.as_str()],
    )
    .unwrap();
}

mod pagination;
mod projections;
mod query_plans;
mod queue_scans;
mod relations;
