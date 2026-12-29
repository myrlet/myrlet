//! Helpers compiled only for the `test-support` feature.
//!
//! Integration tests that launch real Hub processes need to provision state before the
//! Hub opens its database. These helpers create the current schema and seed ordinary rows
//! synchronously, so a fixture never has to drive the async store facade.

use std::path::Path;

use rusqlite::Connection;

use protocol::{ensure_private_dir, sha256_hex, verify_sqlite_sidecars};

use crate::error::StoreError;

/// An in-memory connection with the current schema, for query-plan and performance tests.
pub fn in_memory_connection() -> Result<Connection, StoreError> {
    let connection = Connection::open_in_memory()?;
    crate::schema::initialize(&connection, false)?;
    Ok(connection)
}

/// Create the current schema at `db_path` (when absent) and insert one Admin CLI
/// credential with the given plaintext token value.
pub fn seed_admin_credential_on_disk(
    db_path: &Path,
    credential_id: &str,
    token: &str,
) -> Result<(), StoreError> {
    let parent = db_path
        .parent()
        .ok_or_else(|| StoreError::internal("database path has no parent directory"))?;
    ensure_private_dir(parent)?;
    verify_sqlite_sidecars(db_path)?;
    let existed = std::fs::symlink_metadata(db_path).is_ok();
    let connection = Connection::open(db_path)?;
    if !existed {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(db_path, std::fs::Permissions::from_mode(0o600)).map_err(
            |source| protocol::PathError::Io {
                path: db_path.to_path_buf(),
                source,
            },
        )?;
    }
    crate::schema::initialize(&connection, false)?;
    connection.execute(
        "INSERT OR REPLACE INTO admin_credentials (credential_id, token_sha256, created_at_ms) \
         VALUES (?1, ?2, 0)",
        rusqlite::params![credential_id, sha256_hex(token.as_bytes())],
    )?;
    Ok(())
}

/// Install a one-shot hook that runs inside the Artifact file-I/O phase.
pub fn set_artifact_io_hook(hook: crate::deliverable::test_hooks::Hook) {
    crate::deliverable::test_hooks::set_artifact_io_hook(hook);
}

/// Install a one-shot hook that runs inside the Archive file-I/O phase.
pub fn set_archive_io_hook(hook: crate::archive::test_hooks::Hook) {
    crate::archive::test_hooks::set_archive_io_hook(hook);
}

/// Install a one-shot hook that runs after the backup SQLite snapshot, before file capture.
pub fn set_backup_after_snapshot_hook(hook: crate::backup::test_hooks::Hook) {
    crate::backup::test_hooks::set_after_snapshot_hook(hook);
}
