//! Offline Hub restore: manifest verification, path safety, force/lock guards, and roundtrip.

use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use protocol::{
    ensure_private_dir, sha256_hex, write_private_file_atomic, CreateSpaceRequest, InstanceLock,
    SpaceId,
};
use rusqlite::Connection;
use store::backup::create_backup;
use store::restore::{
    restore_backup, restore_backup_with_failure_after, restore_backup_with_old_move_failure_after,
    RestoreError,
};
use store::HubStore;

const T0: i64 = 1_764_070_000_000;
const TASK_ID: &str = "ABCDEFGHJKMNPQRS";
const ARTIFACT_ID: &str = "art_00000000000000000000000000000001";

fn new_target(root: &std::path::Path, name: &str) -> std::path::PathBuf {
    let target = root.join(name);
    ensure_private_dir(&target).unwrap();
    target
}

fn assert_only_lock(target: &std::path::Path) {
    let names: Vec<_> = std::fs::read_dir(target)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(
        names.iter().all(|name| name == "hub.lock"),
        "unexpected target entries: {names:?}"
    );
}

fn mode(path: &std::path::Path) -> u32 {
    std::fs::symlink_metadata(path)
        .unwrap()
        .permissions()
        .mode()
        & 0o777
}

async fn sample_hub(root: &std::path::Path) -> std::path::PathBuf {
    let hub_dir = root.join("hub");
    ensure_private_dir(&hub_dir).unwrap();
    let store = HubStore::open(&hub_dir.join("hub.sqlite")).unwrap();
    store
        .create_space(
            CreateSpaceRequest {
                id: SpaceId::new("restore-test"),
                name: "Restored".to_string(),
            },
            T0,
        )
        .await
        .unwrap();
    drop(store);
    write_private_file_atomic(
        &hub_dir.join("hub.yaml"),
        b"bindAddr: 127.0.0.1:4140\nuiEnabled: false\n",
    )
    .unwrap();
    ensure_private_dir(&hub_dir.join("archives")).unwrap();
    write_private_file_atomic(
        &hub_dir.join("archives").join(format!("{TASK_ID}.gz")),
        b"compressed archive bytes",
    )
    .unwrap();
    ensure_private_dir(&hub_dir.join("artifacts")).unwrap();
    ensure_private_dir(&hub_dir.join("artifacts").join(TASK_ID)).unwrap();
    write_private_file_atomic(
        &hub_dir.join("artifacts").join(TASK_ID).join(ARTIFACT_ID),
        b"artifact\0bytes",
    )
    .unwrap();
    write_private_file_atomic(&hub_dir.join("hub.lock"), b"stale\n").unwrap();
    write_private_file_atomic(&hub_dir.join("admin.sock"), b"socket").unwrap();
    hub_dir
}

#[tokio::test]
async fn backup_restore_roundtrip_restores_verified_files_and_wal_database() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    let summary = create_backup(&hub_dir, &backup, T0 + 5).unwrap();
    assert_eq!(summary.files, 4);

    let target = new_target(root.path(), "restored-hub");
    let restored = restore_backup(&backup, &target, false).unwrap();
    assert_eq!(restored.files, 4);
    assert_eq!(restored.target, target.to_string_lossy());
    assert_eq!(mode(&target), 0o700);
    assert_eq!(mode(&target.join("hub.sqlite")), 0o600);
    assert_eq!(mode(&target.join("hub.yaml")), 0o600);
    assert_eq!(mode(&target.join("archives")), 0o700);
    assert_eq!(mode(&target.join("artifacts")), 0o700);
    assert_eq!(mode(&target.join("artifacts").join(TASK_ID)), 0o700);
    assert_eq!(
        std::fs::read(target.join("artifacts").join(TASK_ID).join(ARTIFACT_ID)).unwrap(),
        b"artifact\0bytes"
    );
    assert_eq!(
        std::fs::read(target.join("archives").join(format!("{TASK_ID}.gz"))).unwrap(),
        b"compressed archive bytes"
    );
    assert!(target.join("hub.yaml").is_file());
    assert!(target.join("hub.lock").is_file());
    drop(InstanceLock::acquire(&target.join("hub.lock")).expect("restore releases hub.lock"));
    for absent in [
        "manifest.json",
        "admin.sock",
        "hub.sqlite-wal",
        "hub.sqlite-shm",
    ] {
        assert!(
            !target.join(absent).exists(),
            "{absent} must not be restored"
        );
    }

    let connection = Connection::open(target.join("hub.sqlite")).unwrap();
    let integrity: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    let journal: String = connection
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(journal.to_ascii_lowercase(), "wal");
    let name: String = connection
        .query_row(
            "SELECT name FROM spaces WHERE id = ?1",
            ["restore-test"],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(name, "Restored");
}

#[tokio::test]
async fn backup_restore_of_a_legacy_search_database_succeeds_and_open_drops_legacy_tables() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    {
        let conn = Connection::open(hub_dir.join("hub.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE VIRTUAL TABLE task_search USING fts5(title); \
             CREATE VIRTUAL TABLE message_search USING fts5(markdown); \
             CREATE VIRTUAL TABLE document_search USING fts5(markdown); \
             CREATE TABLE search_state (singleton INTEGER PRIMARY KEY NOT NULL, \
                 rebuild_pending INTEGER NOT NULL DEFAULT 0); \
             CREATE TRIGGER task_search_ai AFTER INSERT ON tasks BEGIN \
                 INSERT INTO task_search(rowid, title) VALUES (new.rowid, new.title); END;",
        )
        .unwrap();
    }
    let backup = root.path().join("legacy-search-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();
    let target = new_target(root.path(), "restored-legacy-hub");
    restore_backup(&backup, &target, false).unwrap();

    let store = HubStore::open(&target.join("hub.sqlite")).unwrap();
    drop(store);
    let conn = Connection::open(target.join("hub.sqlite")).unwrap();
    for table in [
        "task_search",
        "message_search",
        "document_search",
        "search_state",
    ] {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_schema WHERE type = 'table' AND name = ?1",
                [table],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0, "legacy table {table} remains after open");
    }
    let triggers: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_schema WHERE type = 'trigger' \
             AND name LIKE 'task_search_%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(triggers, 0, "legacy search trigger remains after open");
}

#[tokio::test]
async fn non_empty_target_needs_force_and_force_removes_stale_state() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();

    let target = root.path().join("existing-hub");
    ensure_private_dir(&target).unwrap();
    write_private_file_atomic(&target.join("hub.sqlite-wal"), b"old wal").unwrap();
    write_private_file_atomic(&target.join("stale.txt"), b"keep me").unwrap();

    let error = restore_backup(&backup, &target, false).unwrap_err();
    assert!(
        matches!(error, RestoreError::TargetNotEmpty(_)),
        "{error:?}"
    );
    assert!(target.join("stale.txt").exists());
    assert!(target.join("hub.sqlite-wal").exists());

    restore_backup(&backup, &target, true).unwrap();
    assert!(!target.join("stale.txt").exists());
    assert!(!target.join("hub.sqlite-wal").exists());
    assert!(target.join("hub.sqlite").is_file());
}

#[tokio::test]
async fn an_active_hub_lock_refuses_restore_even_with_force() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();

    let target = root.path().join("running-hub");
    ensure_private_dir(&target).unwrap();
    write_private_file_atomic(&target.join("old.txt"), b"old").unwrap();
    let lock = InstanceLock::acquire(&target.join("hub.lock")).unwrap();

    let error = restore_backup(&backup, &target, true).unwrap_err();
    assert!(matches!(error, RestoreError::HubLocked(_)), "{error:?}");
    assert!(target.join("old.txt").exists());
    assert!(!target.join("hub.sqlite").exists());

    drop(lock);
    restore_backup(&backup, &target, true).unwrap();
    assert!(target.join("hub.sqlite").is_file());
}

#[tokio::test]
async fn a_tampered_archived_file_fails_manifest_verification_before_target_changes() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();

    let entries = read_entries(&backup);
    let tampered: Vec<(String, Vec<u8>)> = entries
        .into_iter()
        .map(|(path, bytes)| {
            if path == "hub.yaml" {
                (path, b"tampered".to_vec())
            } else {
                (path, bytes)
            }
        })
        .collect();
    let bad_backup = root.path().join("tampered.tar.gz");
    write_entries(&bad_backup, &tampered);

    let target = new_target(root.path(), "target-hub");
    let error = restore_backup(&bad_backup, &target, false).unwrap_err();
    assert!(
        matches!(&error, RestoreError::DigestMismatch(path) if path == "hub.yaml"),
        "{error:?}"
    );
    assert_only_lock(&target);
}

#[tokio::test]
async fn a_path_traversal_entry_is_refused_and_never_written_outside() {
    let root = tempfile::tempdir().unwrap();
    let manifest = serde_json::json!({
        "formatVersion": 1,
        "createdAtMs": T0,
        "hubVersion": "0.1.0",
        "files": [{ "path": "../escape.txt", "sizeBytes": 6, "sha256": sha256_hex(b"escape") }],
        "excluded": ["admin.sock", "hub.lock"],
    });
    let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
    let archive = root.path().join("traversal.tar.gz");
    write_raw_entries(
        &archive,
        &[
            ("manifest.json", &manifest_bytes),
            ("../escape.txt", b"escape"),
        ],
    );
    let target = new_target(root.path(), "target-hub");
    let error = restore_backup(&archive, &target, false).unwrap_err();
    assert!(matches!(error, RestoreError::UnsafePath(_)), "{error:?}");
    assert!(!root.path().join("escape.txt").exists());
    assert_only_lock(&target);
}

#[tokio::test]
async fn forced_restore_rejects_orphaned_claims_before_replacing_the_target() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let db = Connection::open(hub_dir.join("hub.sqlite")).unwrap();
    db.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
    db.execute(
        "INSERT INTO task_claims (task_id, worker_id, slot_id, executor_kind, claimed_at_ms, \
         claimed_context_json) VALUES (?1, '0000000000000000', 'slot-1', 'claude', 1, '{}')",
        [TASK_ID],
    )
    .unwrap();
    drop(db);
    let backup = root.path().join("orphan.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();
    let target = new_target(root.path(), "target");
    let old = target.join("hub.sqlite");
    write_private_file_atomic(&old, b"original").unwrap();

    let error = restore_backup(&backup, &target, true).unwrap_err();
    assert!(
        matches!(error, RestoreError::Database(message) if message.contains("foreign_key_check"))
    );
    assert_eq!(std::fs::read(old).unwrap(), b"original");
}

#[tokio::test]
async fn a_corrupt_restored_database_fails_integrity_verification() {
    let root = tempfile::tempdir().unwrap();
    let bytes = b"not a sqlite database";
    let manifest = serde_json::json!({
        "formatVersion": 1,
        "createdAtMs": T0,
        "hubVersion": "0.1.0",
        "files": [{ "path": "hub.sqlite", "sizeBytes": bytes.len(), "sha256": sha256_hex(bytes) }],
        "excluded": ["admin.sock", "hub.lock"],
    });
    let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
    let archive = root.path().join("corrupt.tar.gz");
    write_raw_entries(
        &archive,
        &[("manifest.json", &manifest_bytes), ("hub.sqlite", bytes)],
    );
    let target = new_target(root.path(), "target-hub");
    let error = restore_backup(&archive, &target, false).unwrap_err();
    assert!(matches!(error, RestoreError::Database(_)), "{error:?}");
    assert_only_lock(&target);
}

#[tokio::test]
async fn zero_byte_and_foreign_sqlite_databases_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    for (name, bytes) in [("empty", Vec::new()), ("foreign", foreign_sqlite_bytes())] {
        let manifest = serde_json::json!({
            "formatVersion": 1,
            "createdAtMs": T0,
            "hubVersion": "0.1.0",
            "files": [{ "path": "hub.sqlite", "sizeBytes": bytes.len(), "sha256": sha256_hex(&bytes) }],
            "excluded": ["admin.sock", "hub.lock"],
        });
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        let archive = root.path().join(format!("{name}.tar.gz"));
        write_raw_entries(
            &archive,
            &[("manifest.json", &manifest_bytes), ("hub.sqlite", &bytes)],
        );
        let target = new_target(root.path(), &format!("{name}-target"));
        let error = restore_backup(&archive, &target, false).unwrap_err();
        assert!(
            matches!(error, RestoreError::Database(_)),
            "{name}: {error:?}"
        );
        assert_only_lock(&target);
    }
}

fn foreign_sqlite_bytes() -> Vec<u8> {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("foreign.sqlite");
    let connection = Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE foreign_table(value TEXT); INSERT INTO foreign_table VALUES ('x');",
        )
        .unwrap();
    drop(connection);
    std::fs::read(path).unwrap()
}

#[test]
fn duplicate_files_and_links_are_rejected_without_replacing_the_target() {
    let root = tempfile::tempdir().unwrap();
    let target = new_target(root.path(), "existing");
    let existing = target.join("hub.yaml");
    std::fs::write(&existing, b"original").unwrap();
    let archive = root.path().join("invalid.tar.gz");
    write_raw_entries(&archive, &[("hub.yaml", b"one"), ("hub.yaml", b"two")]);
    assert!(
        matches!(restore_backup(&archive, &target, true), Err(RestoreError::InvalidArchive(message)) if message.contains("duplicate"))
    );
    write_raw_entries(&archive, &[("/hub.yaml", b"absolute")]);
    assert!(matches!(
        restore_backup(&archive, &target, true),
        Err(RestoreError::UnsafePath(_))
    ));
    for kind in [
        tar::EntryType::Symlink,
        tar::EntryType::Link,
        tar::EntryType::Fifo,
    ] {
        let file = std::fs::File::create(&archive).unwrap();
        let mut builder = tar::Builder::new(GzEncoder::new(file, Compression::default()));
        let mut entry = tar::Header::new_gnu();
        entry.set_entry_type(kind);
        entry.set_size(0);
        if kind == tar::EntryType::Fifo {
            builder
                .append_data(&mut entry, "hub.yaml", std::io::empty())
                .unwrap();
        } else {
            builder
                .append_link(&mut entry, "hub.yaml", "hub.sqlite")
                .unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
        assert!(
            matches!(restore_backup(&archive, &target, true), Err(RestoreError::InvalidArchive(message)) if message.contains("regular file"))
        );
    }
    assert_eq!(std::fs::read(existing).unwrap(), b"original");
}

#[test]
fn restore_rejects_unsupported_and_inconsistent_manifests_before_install() {
    use serde_json::json;
    let root = tempfile::tempdir().unwrap();
    let target = new_target(root.path(), "target");
    let archive = root.path().join("manifest.tar.gz");
    let file = json!({"path":"hub.yaml","sizeBytes":1,"sha256":sha256_hex(b"x")});
    let manifest = |version: u32, files| {
        serde_json::to_vec(&json!({
            "formatVersion": version, "createdAtMs": T0, "hubVersion": "0.1.0",
            "files": files, "excluded": []
        }))
        .unwrap()
    };
    let bytes = manifest(1, json!([]));
    write_raw_entries(
        &archive,
        &[("manifest.json", &bytes), ("manifest.json", &bytes)],
    );
    assert!(
        matches!(restore_backup(&archive, &target, false), Err(RestoreError::ManifestInvalid(message)) if message.contains("more than one"))
    );
    write_raw_entries(&archive, &[("manifest.json", &manifest(2, json!([])))]);
    assert!(matches!(
        restore_backup(&archive, &target, false),
        Err(RestoreError::UnsupportedFormat(2))
    ));
    for (files, reason) in [
        (json!([file, file]), "duplicate manifest path"),
        (json!([]), "not listed"),
        (
            json!([{"path":"hub.sqlite","sizeBytes":1,"sha256":sha256_hex(b"x")}]),
            "missing file",
        ),
    ] {
        write_raw_entries(
            &archive,
            &[("hub.yaml", b"x"), ("manifest.json", &manifest(1, files))],
        );
        assert!(
            matches!(restore_backup(&archive, &target, false), Err(RestoreError::ManifestInvalid(message)) if message.contains(reason))
        );
        assert_only_lock(&target);
    }
}

#[tokio::test]
async fn a_corrupt_gzip_trailer_is_rejected() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();
    let mut bytes = std::fs::read(&backup).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    let corrupt = root.path().join("bad-trailer.tar.gz");
    std::fs::write(&corrupt, bytes).unwrap();
    let target = new_target(root.path(), "trailer-target");
    let error = restore_backup(&corrupt, &target, false).unwrap_err();
    assert!(
        matches!(error, RestoreError::InvalidArchive(_)),
        "{error:?}"
    );
    assert_only_lock(&target);
}

#[tokio::test]
async fn forced_install_failure_rolls_back_the_old_tree() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();
    let target = new_target(root.path(), "rollback-target");
    write_private_file_atomic(&target.join("old.txt"), b"old data").unwrap();

    let error = restore_backup_with_failure_after(&backup, &target, true, 1).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("injected restore install failure"),
        "{error:?}"
    );
    assert_eq!(std::fs::read(target.join("old.txt")).unwrap(), b"old data");
    assert!(!target.join("hub.sqlite").exists());
    assert!(!target.join("hub.yaml").exists());
    assert!(!target.join("archives").exists());
    assert!(!target.join("artifacts").exists());
}

#[tokio::test]
async fn partial_old_tree_move_failure_rolls_back_all_old_entries() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();
    let target = new_target(root.path(), "partial-clear-target");
    write_private_file_atomic(&target.join("old-one.txt"), b"one").unwrap();
    write_private_file_atomic(&target.join("old-two.txt"), b"two").unwrap();

    let error = restore_backup_with_old_move_failure_after(&backup, &target, true, 1).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("injected restore install failure"),
        "{error:?}"
    );
    assert_eq!(std::fs::read(target.join("old-one.txt")).unwrap(), b"one");
    assert_eq!(std::fs::read(target.join("old-two.txt")).unwrap(), b"two");
    assert!(!target.join("hub.sqlite").exists());
}

#[tokio::test]
async fn failed_restore_with_only_a_leftover_lock_can_retry_without_force() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();
    let target = new_target(root.path(), "lock-only-target");

    let error = restore_backup_with_failure_after(&backup, &target, false, 0).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("injected restore install failure"),
        "{error:?}"
    );
    assert!(target.join("hub.lock").is_file());
    assert!(!target.join("hub.sqlite").exists());

    restore_backup(&backup, &target, false).unwrap();
    assert!(target.join("hub.sqlite").is_file());
}

#[tokio::test]
async fn symlinked_or_non_private_target_paths_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();

    let real = new_target(root.path(), "real-target");
    let link = root.path().join("link-target");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(matches!(
        restore_backup(&backup, &link, false),
        Err(RestoreError::InvalidTarget(_))
    ));
    let trailing_slash = std::path::PathBuf::from(format!("{}/", link.display()));
    assert!(matches!(
        restore_backup(&backup, &trailing_slash, false),
        Err(RestoreError::InvalidTarget(_))
    ));
    let trailing_dot = link.join(".");
    assert!(matches!(
        restore_backup(&backup, &trailing_dot, false),
        Err(RestoreError::InvalidTarget(_))
    ));

    let writable_parent = root.path().join("writable-parent");
    ensure_private_dir(&writable_parent).unwrap();
    std::fs::set_permissions(&writable_parent, std::fs::Permissions::from_mode(0o777)).unwrap();
    let child = writable_parent.join("hub");
    ensure_private_dir(&child).unwrap();
    assert!(matches!(
        restore_backup(&backup, &child, false),
        Err(RestoreError::InvalidTarget(_))
    ));

    let permissive = root.path().join("permissive-target");
    ensure_private_dir(&permissive).unwrap();
    std::fs::set_permissions(&permissive, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        restore_backup(&backup, &permissive, false),
        Err(RestoreError::InvalidTarget(_))
    ));
}

#[tokio::test]
async fn restored_tree_preserves_the_target_directories_owner() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();
    let target = new_target(root.path(), "owner-target");
    let target_owner = std::fs::metadata(&target).unwrap();
    restore_backup(&backup, &target, false).unwrap();
    for path in [
        target.join("hub.sqlite"),
        target.join("hub.yaml"),
        target.join("hub.lock"),
        target.join("archives"),
        target.join("artifacts"),
        target.join("artifacts").join(TASK_ID),
    ] {
        let metadata = std::fs::symlink_metadata(&path).unwrap();
        assert_eq!(metadata.uid(), target_owner.uid(), "{}", path.display());
        assert_eq!(metadata.gid(), target_owner.gid(), "{}", path.display());
    }
}

/// Root-only check for the documented service-account deployment flow.
#[tokio::test]
async fn root_restore_preserves_a_non_root_service_owner_and_lock_access() {
    // Re-enter this test as the service account in a separate process. Dropping UID in
    // the multi-threaded parent test process would affect unrelated tests.
    if let Some(target) = std::env::var_os("MYRLET_TEST_RESTORED_SERVICE_DIR") {
        // SAFETY: geteuid only reads the current process credential.
        assert_eq!(unsafe { libc::geteuid() }, 65_534);
        let target = std::path::PathBuf::from(target);
        let _lock = InstanceLock::acquire(&target.join("hub.lock")).unwrap();
        let store = HubStore::open(&target.join("hub.sqlite")).unwrap();
        assert!(store
            .list_spaces()
            .await
            .unwrap()
            .spaces
            .iter()
            .any(|s| s.id.as_str() == "restore-test"));
        store
            .create_space(
                CreateSpaceRequest {
                    id: SpaceId::new("service-write"),
                    name: "Created after restore".into(),
                },
                T0 + 1,
            )
            .await
            .unwrap();
        return;
    }
    // SAFETY: geteuid takes no arguments and only reads the current process credential.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let service_uid = 65_534;
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();
    let target = new_target(root.path(), "service-target");
    std::os::unix::fs::chown(&target, Some(service_uid), Some(service_uid)).unwrap();

    restore_backup(&backup, &target, false).unwrap();
    for path in [
        target.clone(),
        target.join("hub.sqlite"),
        target.join("hub.yaml"),
        target.join("hub.lock"),
        target.join("archives"),
        target.join("artifacts"),
        target.join("artifacts").join(TASK_ID),
    ] {
        let metadata = std::fs::symlink_metadata(&path).unwrap();
        assert_eq!(metadata.uid(), service_uid, "{}", path.display());
        assert_eq!(metadata.gid(), service_uid, "{}", path.display());
    }
    use std::os::unix::process::CommandExt;
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "root_restore_preserves_a_non_root_service_owner_and_lock_access",
        ])
        .env_clear()
        .env("MYRLET_TEST_RESTORED_SERVICE_DIR", &target)
        .uid(service_uid)
        .gid(service_uid)
        .status()
        .unwrap();
    assert!(
        status.success(),
        "the service account can read restored state and acquire its lock"
    );
    let reopened = HubStore::open(&target.join("hub.sqlite")).unwrap();
    assert!(reopened
        .list_spaces()
        .await
        .unwrap()
        .spaces
        .iter()
        .any(|s| s.id.as_str() == "service-write"));
}

#[tokio::test]
async fn a_hard_linked_lock_file_is_rejected_without_truncating_old_data() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();
    let target = new_target(root.path(), "hardlink-target");
    write_private_file_atomic(&target.join("hub.sqlite"), b"old database bytes").unwrap();
    std::fs::hard_link(target.join("hub.sqlite"), target.join("hub.lock")).unwrap();

    let error = restore_backup(&backup, &target, true).unwrap_err();
    assert!(matches!(error, RestoreError::Lock(_)), "{error:?}");
    assert_eq!(
        std::fs::read(target.join("hub.sqlite")).unwrap(),
        b"old database bytes"
    );
    assert_eq!(
        std::fs::symlink_metadata(target.join("hub.lock"))
            .unwrap()
            .nlink(),
        2
    );
}

#[tokio::test]
async fn a_valid_manifest_larger_than_16_mib_restores() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();
    let mut entries = read_entries(&backup);
    let manifest_index = entries
        .iter()
        .position(|(path, _)| path == "manifest.json")
        .unwrap();
    let mut padded = entries[manifest_index].1.clone();
    let target_len = 17 * 1024 * 1024;
    assert!(padded.len() < target_len);
    padded.resize(target_len, b' ');
    entries[manifest_index].1 = padded;
    let large_backup = root.path().join("large-manifest.tar.gz");
    write_entries(&large_backup, &entries);

    let target = new_target(root.path(), "large-manifest-target");
    restore_backup(&large_backup, &target, false).unwrap();
    assert!(target.join("hub.sqlite").is_file());
}

fn read_entries(path: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let decoder = GzDecoder::new(std::fs::File::open(path).unwrap());
    let mut archive = tar::Archive::new(decoder);
    let mut entries = Vec::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let name = entry.path().unwrap().to_string_lossy().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        entries.push((name, bytes));
    }
    entries
}

fn write_entries(path: &std::path::Path, entries: &[(String, Vec<u8>)]) {
    let headers: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
        .collect();
    write_raw_entries(path, &headers);
}

fn write_raw_entries(path: &std::path::Path, entries: &[(&str, &[u8])]) {
    let file = std::fs::File::create(path).unwrap();
    let encoder = GzEncoder::new(file, Compression::default());
    let mut builder = tar::Builder::new(encoder);
    for (name, bytes) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o600);
        header.set_mtime(0);
        let name_bytes = name.as_bytes();
        assert!(name_bytes.len() < 100);
        let gnu = header.as_gnu_mut().unwrap();
        gnu.name[..name_bytes.len()].copy_from_slice(name_bytes);
        header.set_cksum();
        builder.append(&header, *bytes).unwrap();
    }
    let encoder = builder.into_inner().unwrap();
    encoder.finish().unwrap();
}

#[tokio::test]
async fn root_restore_rejects_untrusted_ancestor_ownership_and_sticky_owner() {
    // SAFETY: geteuid takes no arguments and only reads the current process credential.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();
    let untrusted_uid = 65_534;

    // A 0700 ancestor owned by an unprivileged user can redirect where root installs data.
    let user_ancestor = root.path().join("user-ancestor");
    ensure_private_dir(&user_ancestor).unwrap();
    std::os::unix::fs::chown(&user_ancestor, Some(untrusted_uid), Some(untrusted_uid)).unwrap();
    let target = user_ancestor.join("hub");
    ensure_private_dir(&target).unwrap();
    let error = restore_backup(&backup, &target, false).unwrap_err();
    assert!(
        matches!(error, RestoreError::InvalidTarget(_)),
        "non-root-owned ancestor must be refused: {error:?}"
    );
    assert!(!target.join("hub.sqlite").exists());

    // A sticky ancestor owned by an unprivileged user lets that owner displace entries.
    let sticky_ancestor = root.path().join("sticky-ancestor");
    ensure_private_dir(&sticky_ancestor).unwrap();
    std::fs::set_permissions(&sticky_ancestor, std::fs::Permissions::from_mode(0o1777)).unwrap();
    std::os::unix::fs::chown(&sticky_ancestor, Some(untrusted_uid), Some(untrusted_uid)).unwrap();
    let target = sticky_ancestor.join("hub");
    ensure_private_dir(&target).unwrap();
    let error = restore_backup(&backup, &target, false).unwrap_err();
    assert!(
        matches!(error, RestoreError::InvalidTarget(_)),
        "non-root-owned sticky ancestor must be refused: {error:?}"
    );
    assert!(!target.join("hub.sqlite").exists());
}

#[tokio::test]
async fn target_directory_without_owner_write_access_is_rejected() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();
    let target = new_target(root.path(), "unwritable-target");
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o500)).unwrap();
    let error = restore_backup(&backup, &target, false).unwrap_err();
    assert!(matches!(error, RestoreError::InvalidTarget(_)), "{error:?}");
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_only_lock(&target);
}

#[tokio::test]
async fn root_restore_rejects_a_read_only_target_lock() {
    // SAFETY: geteuid takes no arguments and only reads the current process credential.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let hub_dir = sample_hub(root.path()).await;
    let backup = root.path().join("hub-backup.tar.gz");
    create_backup(&hub_dir, &backup, T0).unwrap();
    let target = new_target(root.path(), "readonly-lock-target");
    write_private_file_atomic(&target.join("hub.lock"), b"old lock\n").unwrap();
    std::fs::set_permissions(
        target.join("hub.lock"),
        std::fs::Permissions::from_mode(0o400),
    )
    .unwrap();
    let error = restore_backup(&backup, &target, false).unwrap_err();
    assert!(matches!(error, RestoreError::Lock(_)), "{error:?}");
    assert_eq!(
        std::fs::read(target.join("hub.lock")).unwrap(),
        b"old lock\n"
    );
}
