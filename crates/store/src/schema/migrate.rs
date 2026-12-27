//! Targeted cutovers for existing, recognized Myrlet catalogs.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection};

use super::catalog::column_exists;

pub(super) fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    drop_legacy_search_schema(conn)?;
    cutover_legacy_coordination_rows(conn)?;
    cutover_admin_credential_columns(conn)?;
    ensure_extension_columns(conn)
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

fn drop_legacy_search_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(LEGACY_SEARCH_DROP)?;
    tx.commit()
}

/// Add the scoped-credential columns to a recognized database created by the immediately
/// preceding pre-release schema. Both additions happen in one transaction, so an error
/// never leaves a half-migrated `admin_credentials` table.
fn cutover_admin_credential_columns(conn: &Connection) -> Result<(), rusqlite::Error> {
    let mut columns = HashSet::new();
    {
        let mut stmt = conn.prepare("PRAGMA table_info(admin_credentials)")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for row in rows {
            columns.insert(row?);
        }
    }
    if columns.contains("tier") && columns.contains("label") {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    if !columns.contains("tier") {
        tx.execute_batch(
            "ALTER TABLE admin_credentials ADD COLUMN tier TEXT NOT NULL DEFAULT 'admin' \
             CHECK (tier IN ('admin', 'owner', 'readonly'))",
        )?;
    }
    if !columns.contains("label") {
        tx.execute_batch("ALTER TABLE admin_credentials ADD COLUMN label TEXT")?;
    }
    tx.commit()
}

/// Remove legacy Coordination Group shell rows (`status IS NULL`) from an existing Hub
/// database in one transaction, promoting their children to the nearest surviving ancestor.
///
/// Coordination Groups had no execution state, claim, Round, dependency, or deliverable, so
/// deleting the shell rows and recomputing the surviving children's tree position is enough
/// to keep the Task Tree consistent under the unified ten-status model.
fn cutover_legacy_coordination_rows(conn: &Connection) -> Result<(), rusqlite::Error> {
    let has_legacy: bool = conn.query_row(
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
    let tx = conn.unchecked_transaction()?;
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
    let survivors: Vec<String> = tasks
        .iter()
        .filter(|(_, task)| !task.legacy)
        .map(|(id, _)| id.clone())
        .collect();
    let new_parents: HashMap<String, Option<String>> = survivors
        .iter()
        .map(|id| {
            (
                id.clone(),
                effective_parent(tasks[id].parent.clone(), &tasks),
            )
        })
        .collect();
    for id in &survivors {
        let mut root = id.clone();
        let mut depth = 1_i64;
        let mut seen = HashSet::from([id.clone()]);
        let mut parent = new_parents.get(id).cloned().flatten();
        while let Some(parent_id) = parent {
            if !seen.insert(parent_id.clone()) {
                root = id.clone();
                depth = 1;
                break;
            }
            root = parent_id.clone();
            depth += 1;
            parent = new_parents.get(&parent_id).cloned().flatten();
        }
        let task = &tasks[id];
        let parent = new_parents.get(id).cloned().flatten();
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
    tx.commit()
}

/// Add columns introduced after a pre-release database was created. Existing rows keep
/// their data, and a current database is left unchanged.
fn ensure_extension_columns(conn: &Connection) -> Result<(), rusqlite::Error> {
    let tx = conn.unchecked_transaction()?;
    if !column_exists(&tx, "enrollment_codes", "auto_approve")? {
        tx.execute_batch(
            "ALTER TABLE enrollment_codes ADD COLUMN auto_approve INTEGER NOT NULL DEFAULT 0 \
             CHECK (auto_approve IN (0, 1));",
        )?;
    }
    if !column_exists(&tx, "webhooks", "headers_nonce")? {
        tx.execute_batch("ALTER TABLE webhooks ADD COLUMN headers_nonce BLOB;")?;
    }
    if !column_exists(&tx, "webhooks", "headers_ciphertext")? {
        tx.execute_batch("ALTER TABLE webhooks ADD COLUMN headers_ciphertext BLOB;")?;
    }
    tx.commit()
}
