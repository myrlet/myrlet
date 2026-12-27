//! Online Hub backup: consistent WAL snapshot, archive manifest, and exclusions.

use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use flate2::read::GzDecoder;
use protocol::{
    ensure_private_dir, sha256_hex, write_private_file_atomic, CreateSpaceRequest,
    LocalAdminCommand, SpaceId, UpdateSpaceRequest,
};
use rusqlite::Connection;
use store::{HubStore, StoreError};

const T0: i64 = 1_764_070_000_000;
const TASK_ID: &str = "ABCDEFGHJKMNPQRS";
const ARTIFACT_ID: &str = "art_00000000000000000000000000000001";

fn digest(bytes: &[u8]) -> (u64, String) {
    (bytes.len() as u64, sha256_hex(bytes))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_writes_produce_a_consistent_verified_backup() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = root.path().join("hub");
    let store = HubStore::open(&hub_dir.join("hub.sqlite")).unwrap();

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
    write_private_file_atomic(
        &hub_dir
            .join("archives")
            .join(".myrlet-upload-inflight000000000000000.part"),
        b"reserved staging file",
    )
    .unwrap();
    ensure_private_dir(&hub_dir.join("artifacts")).unwrap();
    ensure_private_dir(&hub_dir.join("artifacts").join(TASK_ID)).unwrap();
    write_private_file_atomic(
        &hub_dir.join("artifacts").join(TASK_ID).join(ARTIFACT_ID),
        b"artifact\0bytes",
    )
    .unwrap();
    write_private_file_atomic(&hub_dir.join("hub.lock"), b"lock").unwrap();
    write_private_file_atomic(&hub_dir.join("admin.sock"), b"socket").unwrap();

    let space_id = SpaceId::new("export-test");
    store
        .create_space(
            CreateSpaceRequest {
                id: space_id.clone(),
                name: "Before".to_string(),
            },
            T0,
        )
        .await
        .unwrap();
    let store = Arc::new(store);

    let stop = Arc::new(AtomicBool::new(false));
    let writer = tokio::spawn({
        let store = Arc::clone(&store);
        let stop = Arc::clone(&stop);
        let space_id = space_id.clone();
        async move {
            let mut writes = 0u64;
            while !stop.load(Ordering::Acquire) {
                writes += 1;
                store
                    .update_space(
                        space_id.clone(),
                        UpdateSpaceRequest {
                            name: Some(format!("After {writes}")),
                        },
                        T0 + writes as i64,
                    )
                    .await
                    .expect("a concurrent Hub write succeeds during backup");
                if writes.is_multiple_of(16) {
                    tokio::task::yield_now().await;
                }
            }
            writes
        }
    });

    let output = root.path().join("hub-backup.tar.gz");
    let (reply, events) = store
        .run_local_admin(
            LocalAdminCommand::Backup {
                output: output.to_string_lossy().into_owned(),
            },
            T0 + 5,
        )
        .await
        .unwrap();
    stop.store(true, Ordering::Release);
    let writes = writer.await.unwrap();

    assert!(
        writes > 0,
        "concurrent Hub writes completed during the backup"
    );
    assert!(events.is_empty());
    assert!(reply.ok);
    let summary = reply.backup.as_ref().expect("backup receipt");
    assert_eq!(summary.output, output.to_string_lossy());
    assert_eq!(summary.files, 4);

    assert_eq!(
        std::fs::metadata(&output).unwrap().permissions().mode() & 0o777,
        0o600,
        "the backup archive is private"
    );
    let archive_bytes = std::fs::read(&output).unwrap();
    assert_eq!(summary.bytes, archive_bytes.len() as u64);
    assert_eq!(summary.sha256, sha256_hex(&archive_bytes));

    let mut entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let decoder = GzDecoder::new(archive_bytes.as_slice());
    let mut archive = tar::Archive::new(decoder);
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        entries.insert(path, bytes);
    }
    let paths: Vec<&str> = entries.keys().map(String::as_str).collect();
    assert!(entries.contains_key("manifest.json"), "{paths:?}");
    assert!(entries.contains_key("hub.sqlite"), "{paths:?}");
    assert!(entries.contains_key("hub.yaml"), "{paths:?}");
    assert!(
        entries.contains_key(&format!("archives/{TASK_ID}.gz")),
        "{paths:?}"
    );
    assert!(
        entries.contains_key(&format!("artifacts/{TASK_ID}/{ARTIFACT_ID}")),
        "{paths:?}"
    );
    for excluded in ["admin.sock", "hub.lock", ".myrlet-upload-"] {
        assert!(
            paths.iter().all(|path| !path.contains(excluded)),
            "{excluded} must be excluded: {paths:?}"
        );
    }

    let manifest: serde_json::Value = serde_json::from_slice(&entries["manifest.json"]).unwrap();
    assert_eq!(manifest["createdAtMs"], T0 + 5);
    assert_eq!(manifest["formatVersion"], 1);
    let excluded: Vec<&str> = manifest["excluded"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert!(excluded.contains(&"admin.sock"), "{excluded:?}");
    assert!(excluded.contains(&"hub.lock"), "{excluded:?}");
    let files = manifest["files"].as_array().unwrap();
    assert_eq!(files.len(), 4);
    assert!(
        files.iter().all(|file| file["path"] != "manifest.json"),
        "the manifest does not hash itself"
    );
    for file in files {
        let path = file["path"].as_str().unwrap();
        let bytes = entries
            .get(path)
            .unwrap_or_else(|| panic!("manifest path {path} is archived"));
        let (size, sha256) = digest(bytes);
        assert_eq!(file["sizeBytes"], size, "{path}");
        assert_eq!(file["sha256"], sha256, "{path}");
    }

    // SQLite snapshot validity: integrity_check passes, WAL mode is retained, and the
    // concurrently updated data is present.
    let extracted = tempfile::tempdir().unwrap();
    let snapshot = extracted.path().join("hub.sqlite");
    std::fs::write(&snapshot, &entries["hub.sqlite"]).unwrap();
    let connection = Connection::open(&snapshot).unwrap();
    let integrity: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    let journal_mode: String = connection
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
    let name: String = connection
        .query_row(
            "SELECT name FROM spaces WHERE id = ?1",
            [space_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(name.starts_with("After ") || name == "Before", "{name}");

    // A second backup to the same path is refused.
    let error = store
        .run_local_admin(
            LocalAdminCommand::Backup {
                output: output.to_string_lossy().into_owned(),
            },
            T0 + 6,
        )
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)), "{error:?}");
}

#[tokio::test]
async fn a_relative_backup_output_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = root.path().join("hub");
    let store = HubStore::open(&hub_dir.join("hub.sqlite")).unwrap();
    let error = store
        .run_local_admin(
            LocalAdminCommand::Backup {
                output: "relative.tar.gz".to_string(),
            },
            T0,
        )
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)), "{error:?}");
}

#[test]
fn backup_rejects_symlinks_and_non_private_tree_entries_without_publishing() {
    use std::fs::{set_permissions, Permissions};
    use std::os::unix::fs::symlink;
    use store::backup::{create_backup, BackupError};

    for tree in ["archives", "artifacts"] {
        for case in [
            "root",
            "dangling",
            "nested",
            "staging",
            "directory_mode",
            "file_mode",
        ] {
            let root = tempfile::tempdir().unwrap();
            let hub_dir = root.path().join("hub");
            let _store = HubStore::open(&hub_dir.join("hub.sqlite")).unwrap();
            let outside = root.path().join("outside");
            ensure_private_dir(&outside).unwrap();
            write_private_file_atomic(&outside.join("unrelated"), b"not backup data").unwrap();
            let path = hub_dir.join(tree);
            match case {
                "root" => symlink(&outside, &path).unwrap(),
                "dangling" => symlink(root.path().join("missing"), &path).unwrap(),
                _ => {
                    ensure_private_dir(&path).unwrap();
                    let nested = path.join(TASK_ID);
                    ensure_private_dir(&nested).unwrap();
                    match case {
                        "nested" => symlink(&outside, nested.join("link")).unwrap(),
                        "staging" => symlink(&outside, nested.join(".myrlet-upload-link")).unwrap(),
                        "directory_mode" => {
                            set_permissions(&nested, Permissions::from_mode(0o755)).unwrap()
                        }
                        "file_mode" => {
                            let file = nested.join("public");
                            write_private_file_atomic(&file, b"data").unwrap();
                            set_permissions(file, Permissions::from_mode(0o644)).unwrap();
                        }
                        _ => unreachable!(),
                    }
                }
            }
            let output = root.path().join("backup.tar.gz");
            assert!(
                matches!(
                    create_backup(&hub_dir, &output, T0),
                    Err(BackupError::Archive)
                ),
                "{tree}/{case}"
            );
            assert!(!output.exists());
        }
    }
}
