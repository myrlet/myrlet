//! Offline Hub restore: manifest verification, path safety, force/lock guards, and roundtrip.

use std::io::Read;
use std::os::unix::fs::PermissionsExt;

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use protocol::{
    ensure_private_dir, sha256_hex, write_private_file_atomic, CreateSpaceRequest, InstanceLock,
    SpaceId,
};
use rusqlite::Connection;
use store::backup::create_backup;
use store::restore::{restore_backup, RestoreError};
use store::HubStore;

const T0: i64 = 1_764_070_000_000;
const TASK_ID: &str = "ABCDEFGHJKMNPQRS";
const ARTIFACT_ID: &str = "art_00000000000000000000000000000001";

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

    let target = root.path().join("restored-hub");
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

    let target = root.path().join("target-hub");
    let error = restore_backup(&bad_backup, &target, false).unwrap_err();
    assert!(
        matches!(&error, RestoreError::DigestMismatch(path) if path == "hub.yaml"),
        "{error:?}"
    );
    assert!(
        !target.exists(),
        "verification fails before touching the target"
    );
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
    let target = root.path().join("target-hub");
    let error = restore_backup(&archive, &target, false).unwrap_err();
    assert!(matches!(error, RestoreError::UnsafePath(_)), "{error:?}");
    assert!(!root.path().join("escape.txt").exists());
    assert!(!target.exists());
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
    let target = root.path().join("target-hub");
    let error = restore_backup(&archive, &target, false).unwrap_err();
    assert!(matches!(error, RestoreError::Database(_)), "{error:?}");
    assert!(!target.exists());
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
