//! Targeted cutovers for existing, recognized Myrlet catalogs.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Transaction};

use super::catalog::column_exists;
use super::{
    AUTH_INDEXES, PAGE_INDEXES, PARTIAL_QUERY_INDEXES, REFERENCE_INDEXES, ROUND_STATS_INDEXES,
    ROUND_USAGE_INDEXES,
};

pub(super) fn migrate(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(LEGACY_SEARCH_DROP)?;
    cutover_legacy_coordination_rows(tx)?;
    ensure_extension_columns(tx)?;
    tx.execute_batch(PAGE_INDEXES)?;
    tx.execute_batch(REFERENCE_INDEXES)?;
    tx.execute_batch(ROUND_USAGE_INDEXES)?;
    tx.execute_batch(ROUND_STATS_INDEXES)?;
    tx.execute_batch(PARTIAL_QUERY_INDEXES)?;
    tx.execute_batch(AUTH_INDEXES)?;
    // Each legacy single-column index is a strict prefix of its replacement.
    tx.execute_batch(
        "DROP INDEX IF EXISTS idx_tasks_space;
         DROP INDEX IF EXISTS idx_tasks_status_created;
         DROP INDEX IF EXISTS idx_tasks_parent;
         DROP INDEX IF EXISTS idx_tasks_owner;",
    )
}

/// Drop obsolete full-text search tables and synchronization triggers from a recognized
/// existing database before serving. The current schema has no search tables; this only
/// removes leftover pre-release objects and is a no-op on a current database.
const LEGACY_SEARCH_DROP: &str = r#"
DROP TRIGGER IF EXISTS task_search_ai;
DROP TRIGGER IF EXISTS task_search_ad;
DROP TRIGGER IF EXISTS task_search_au;
DROP TRIGGER IF EXISTS message_search_ai;
DROP TRIGGER IF EXISTS message_search_ad;
DROP TRIGGER IF EXISTS message_search_au;
DROP TRIGGER IF EXISTS document_search_ai;
DROP TRIGGER IF EXISTS document_search_ad;
DROP TRIGGER IF EXISTS document_search_au;
DROP TABLE IF EXISTS task_search;
DROP TABLE IF EXISTS message_search;
DROP TABLE IF EXISTS document_search;
DROP TABLE IF EXISTS search_state;
"#;

/// Remove legacy Coordination Group shell rows (`status IS NULL`) from an existing Hub
/// database in one transaction, promoting their children to the nearest surviving ancestor.
///
/// Coordination Groups had no execution state, claim, Round, dependency, or deliverable, so
/// deleting the shell rows and recomputing the surviving children's tree position is enough
/// to keep the Task Tree consistent under the unified ten-status model.
fn cutover_legacy_coordination_rows(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    let has_legacy: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE status IS NULL)",
        [],
        |row| row.get(0),
    )?;
    if !has_legacy {
        return Ok(());
    }
    struct StoredTask {
        parent: Option<String>,
        root: String,
        depth: i64,
        legacy: bool,
    }
    fn effective_parent(
        mut parent: Option<String>,
        tasks: &HashMap<String, StoredTask>,
    ) -> Option<String> {
        let mut seen = HashSet::new();
        while let Some(id) = parent {
            if !seen.insert(id.clone()) {
                return None;
            }
            match tasks.get(&id) {
                Some(task) if task.legacy => parent = task.parent.clone(),
                Some(_) => return Some(id),
                None => return None,
            }
        }
        None
    }
    let mut tasks: HashMap<String, StoredTask> = HashMap::new();
    {
        let mut stmt = tx
            .prepare("SELECT id, parent_task_id, root_task_id, depth, status IS NULL FROM tasks")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, bool>(4)?,
            ))
        })?;
        for row in rows {
            let (id, parent, root, depth, legacy) = row?;
            tasks.insert(
                id,
                StoredTask {
                    parent,
                    root,
                    depth,
                    legacy,
                },
            );
        }
    }
    let new_parents: HashMap<_, _> = tasks
        .iter()
        .filter(|(_, task)| !task.legacy)
        .map(|(id, task)| (id.as_str(), effective_parent(task.parent.clone(), &tasks)))
        .collect();
    for (id, task) in tasks.iter().filter(|(_, task)| !task.legacy) {
        let mut root = id.clone();
        let mut depth = 1_i64;
        let mut seen = HashSet::from([id.clone()]);
        let parent = new_parents.get(id.as_str()).cloned().flatten();
        let mut ancestor = parent.clone();
        while let Some(parent_id) = ancestor {
            if !seen.insert(parent_id.clone()) {
                root = id.clone();
                depth = 1;
                break;
            }
            root = parent_id.clone();
            depth += 1;
            ancestor = new_parents.get(parent_id.as_str()).cloned().flatten();
        }
        if task.parent == parent && task.root == root && task.depth == depth {
            continue;
        }
        tx.execute(
            "UPDATE tasks SET parent_task_id = ?1, root_task_id = ?2, depth = ?3 WHERE id = ?4",
            params![parent, root, depth, id],
        )?;
    }
    tx.execute(
        "UPDATE tasks SET source_task_id = NULL \
         WHERE source_task_id IN (SELECT id FROM tasks WHERE status IS NULL)",
        [],
    )?;
    tx.execute("DELETE FROM tasks WHERE status IS NULL", [])?;
    Ok(())
}

/// Add columns introduced after a pre-release database was created. Existing rows keep
/// their data, and a current database is left unchanged.
fn ensure_extension_columns(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    if !column_exists(tx, "admin_credentials", "tier")? {
        tx.execute_batch(
            "ALTER TABLE admin_credentials ADD COLUMN tier TEXT NOT NULL DEFAULT 'admin' \
             CHECK (tier IN ('admin', 'owner', 'readonly'))",
        )?;
    }
    if !column_exists(tx, "admin_credentials", "label")? {
        tx.execute_batch("ALTER TABLE admin_credentials ADD COLUMN label TEXT")?;
    }
    if !column_exists(tx, "enrollment_codes", "auto_approve")? {
        tx.execute_batch(
            "ALTER TABLE enrollment_codes ADD COLUMN auto_approve INTEGER NOT NULL DEFAULT 0 \
             CHECK (auto_approve IN (0, 1));",
        )?;
    }
    if !column_exists(tx, "webhooks", "headers_nonce")? {
        tx.execute_batch("ALTER TABLE webhooks ADD COLUMN headers_nonce BLOB;")?;
    }
    if !column_exists(tx, "webhooks", "headers_ciphertext")? {
        tx.execute_batch("ALTER TABLE webhooks ADD COLUMN headers_ciphertext BLOB;")?;
    }
    Ok(())
}
