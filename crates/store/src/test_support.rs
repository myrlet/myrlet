//! Helpers compiled for unit tests and the `test-support` feature.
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

/// Run `fetch` and report how many SQL statements began executing during it.
///
/// Every statement that starts running fires one `SQLITE_TRACE_STMT` event, including
/// re-executions of a cached statement, so the count is the number of store queries issued
/// while the trace was armed. A regression uses this to prove the query count is independent
/// of the number of rows apart from documented parameter chunking.
pub fn count_statements<T>(
    conn: &Connection,
    fetch: impl FnOnce(&Connection) -> Result<T, StoreError>,
) -> Result<(T, usize), StoreError> {
    count_traced_statements(conn, None, fetch)
}

/// Run `fetch` and report how many started statements had `needle` in their SQL text.
///
/// This is a targeted check, not a general instrumentation layer: it proves a specific
/// query is issued or skipped by a projection. A statement whose text SQLite does not
/// expose is not counted.
pub fn count_statements_containing<T>(
    conn: &Connection,
    needle: &'static str,
    fetch: impl FnOnce(&Connection) -> Result<T, StoreError>,
) -> Result<(T, usize), StoreError> {
    count_traced_statements(conn, Some(needle), fetch)
}

fn count_traced_statements<T>(
    conn: &Connection,
    needle: Option<&'static str>,
    fetch: impl FnOnce(&Connection) -> Result<T, StoreError>,
) -> Result<(T, usize), StoreError> {
    use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rusqlite::ffi;

    struct Ctx {
        needle: Option<&'static str>,
        count: AtomicUsize,
    }

    extern "C" fn tally(
        _event: c_uint,
        ctx: *mut c_void,
        _stmt: *mut c_void,
        sql: *mut c_void,
    ) -> c_int {
        // SAFETY: `ctx` points at the `Ctx` armed below, which outlives the trace.
        let ctx = unsafe { &*(ctx as *const Ctx) };
        match ctx.needle {
            None => {
                ctx.count.fetch_add(1, Ordering::Relaxed);
            }
            Some(needle) => {
                if !sql.is_null() {
                    // SAFETY: `sql` is non-null here and SQLite guarantees it is a
                    // NUL-terminated string valid for the callback's duration.
                    let text = unsafe { CStr::from_ptr(sql as *const c_char) }.to_string_lossy();
                    if text.contains(needle) {
                        ctx.count.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
        c_int::from(0)
    }

    /// Unregisters the trace callback on drop.
    ///
    /// The guard is declared after the counter, so a normal return and a panic unwind
    /// both drop it before the counter's storage is freed. SQLite may only hold the
    /// callback for as long as that counter is alive.
    struct TraceGuard {
        handle: *mut ffi::sqlite3,
    }

    impl Drop for TraceGuard {
        fn drop(&mut self) {
            // SAFETY: `handle` is the live connection this guard was armed on and is still
            // open (the caller holds `conn`). Clearing with no callback cannot invoke it.
            unsafe { ffi::sqlite3_trace_v2(self.handle, 0, None, std::ptr::null_mut()) };
        }
    }

    let ctx = Box::new(Ctx {
        needle,
        count: AtomicUsize::new(0),
    });
    let raw = (&*ctx as *const Ctx).cast_mut().cast::<c_void>();
    // SAFETY: `conn.handle()` is live for the call's duration, and the callback matches
    // the signature `sqlite3_trace_v2` expects. The guard drops before `ctx`.
    let handle = unsafe { conn.handle() };
    // SAFETY: registering a trace hook on the live handle with a matching lifetime.
    let armed = unsafe { ffi::sqlite3_trace_v2(handle, ffi::SQLITE_TRACE_STMT, Some(tally), raw) };
    if armed != ffi::SQLITE_OK {
        return Err(StoreError::internal("could not arm the statement trace"));
    }
    let _guard = TraceGuard { handle };
    let result = fetch(conn);
    Ok((result?, ctx.count.load(Ordering::Relaxed)))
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
