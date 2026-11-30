//! The Hub installation ID lives in the singleton `hub_settings` row and never moves.

use myrlet_store::HubStore;

fn temp_db() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hub").join("hub.sqlite");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            path.parent().unwrap(),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
    }
    (dir, path)
}

async fn load(path: &std::path::Path) -> String {
    HubStore::open(path).unwrap().hub_id().await.unwrap()
}

/// A fresh database seeds one canonical `hub_` identifier.
#[tokio::test]
async fn fresh_database_generates_a_canonical_hub_id() {
    let (_dir, path) = temp_db();
    let hub_id = load(&path).await;
    assert!(hub_id.starts_with("hub_"), "{hub_id}");
    let suffix = &hub_id["hub_".len()..];
    assert_eq!(suffix.len(), 32, "{hub_id}");
    assert!(
        suffix.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "{hub_id}"
    );
}

/// Reopening the same database (a Hub restart) returns the stored identifier unchanged.
#[tokio::test]
async fn hub_id_is_stable_across_reopen() {
    let (_dir, path) = temp_db();
    let first = load(&path).await;
    drop(HubStore::open(&path).unwrap());
    let second = load(&path).await;
    assert_eq!(first, second);
}

/// Two independent databases get distinct identifiers.
#[tokio::test]
async fn independent_databases_get_distinct_hub_ids() {
    let (_dir_a, path_a) = temp_db();
    let (_dir_b, path_b) = temp_db();
    assert_ne!(load(&path_a).await, load(&path_b).await);
}
