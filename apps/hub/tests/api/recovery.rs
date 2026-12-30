//! Exclusive Hub startup reconciles unreferenced Artifact and Archive files before serving.

use std::io::Write;
use std::time::Duration;

use flate2::write::GzEncoder;
use flate2::Compression;
use protocol::{ensure_private_dir, sha256_hex, write_private_file_atomic, MyrletHome, TaskId};
use rusqlite::Connection;
use store::HubStore;

use crate::common::{ADMIN, ADMIN_CREDENTIAL_ID};

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

async fn start_test_hub(
    home: MyrletHome,
) -> (tokio::task::JoinHandle<Result<(), hub::HubError>>, String) {
    let client = reqwest::Client::new();
    for _ in 0..5 {
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let config = hub::HubConfig {
            bind_addr: format!("127.0.0.1:{port}").parse().unwrap(),
            home: home.clone(),
            shutdown_timeout_ms: 1_000,
            ui_enabled: false,
            archive_retention_days: None,
            webhooks: Vec::new(),
            mcp: Default::default(),
        };
        let base = format!("http://127.0.0.1:{port}");
        let mut serve = tokio::spawn(hub::serve(config));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if serve.is_finished() {
                match (&mut serve).await {
                    Ok(Err(hub::HubError::Io(_))) => break,
                    outcome => panic!("hub exited before becoming healthy: {outcome:?}"),
                }
            }
            let healthy = client
                .get(format!("{base}/v1/health"))
                .timeout(Duration::from_secs(1))
                .send()
                .await
                .is_ok_and(|response| response.status().is_success());
            if healthy {
                return (serve, base);
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "hub did not become healthy in time"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    panic!("hub never bound a loopback port");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hub_startup_reconciles_orphan_artifacts_and_archives_before_serving() {
    let root = tempfile::tempdir().unwrap();
    let home = MyrletHome::resolve(Some(root.path())).unwrap();
    HubStore::seed_admin_credential_on_disk(&home.hub_database(), ADMIN_CREDENTIAL_ID, ADMIN)
        .unwrap();

    let task = TaskId::generate();
    let orphan_task = TaskId::generate();
    let artifact_bytes = b"referenced artifact bytes";
    let archive_raw = b"referenced archive bytes";
    let archive_compressed = gzip(archive_raw);
    let now = protocol::now_ms();

    {
        let conn = Connection::open(home.hub_database()).unwrap();
        conn.execute(
            "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
             status, created_at_ms, updated_at_ms) \
             VALUES (?1, ?1, 0, 'general', 'startup-reconcile', '{}', 'running', ?2, ?2)",
            rusqlite::params![task.as_str(), now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_artifacts (task_id, artifact_id, name, media_type, size_bytes, \
             sha256, created_at_ms, confirmed_at_ms) \
             VALUES (?1, 'art_kept', 'kept.bin', 'application/octet-stream', ?2, ?3, ?4, ?4)",
            rusqlite::params![
                task.as_str(),
                artifact_bytes.len() as i64,
                sha256_hex(artifact_bytes),
                now
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_archives (task_id, storage_path, compressed_length, raw_length, \
             raw_sha256, confirmed_at_ms, updated_at_ms, pruned_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, NULL)",
            rusqlite::params![
                task.as_str(),
                format!("{}.gz", task.as_str()),
                archive_compressed.len() as i64,
                archive_raw.len() as i64,
                sha256_hex(archive_raw),
                now
            ],
        )
        .unwrap();
    }

    let artifacts_root = home.hub_artifacts_dir();
    let task_artifacts = artifacts_root.join(task.as_str());
    ensure_private_dir(&artifacts_root).unwrap();
    ensure_private_dir(&task_artifacts).unwrap();
    let kept_artifact = task_artifacts.join("art_kept");
    write_private_file_atomic(&kept_artifact, artifact_bytes).unwrap();
    let orphan_artifact = task_artifacts.join("art_orphan");
    write_private_file_atomic(&orphan_artifact, b"orphan artifact").unwrap();
    let artifact_temp = artifacts_root.join(format!(".myrlet-upload-{}", "a".repeat(24)));
    write_private_file_atomic(&artifact_temp, b"partial artifact").unwrap();
    let artifact_noncanonical = task_artifacts.join("notes.txt");
    write_private_file_atomic(&artifact_noncanonical, b"not an Artifact ID").unwrap();

    let archives_root = home.hub_archives_dir();
    ensure_private_dir(&archives_root).unwrap();
    let kept_archive = archives_root.join(format!("{}.gz", task.as_str()));
    write_private_file_atomic(&kept_archive, &archive_compressed).unwrap();
    let orphan_archive = archives_root.join(format!("{}.gz", orphan_task.as_str()));
    write_private_file_atomic(&orphan_archive, &gzip(b"orphan archive")).unwrap();
    let archive_temp = archives_root.join(format!(".myrlet-upload-{}.part", "b".repeat(24)));
    write_private_file_atomic(&archive_temp, b"partial archive").unwrap();
    let archive_noncanonical = archives_root.join("not-a-task.gz");
    write_private_file_atomic(&archive_noncanonical, &gzip(b"unowned")).unwrap();

    let (serve, base) = start_test_hub(home).await;
    let client = reqwest::Client::new();

    assert!(
        !orphan_artifact.exists(),
        "unreferenced canonical Artifact file is removed at startup"
    );
    assert!(
        !artifact_temp.exists(),
        "abandoned Artifact upload temp is removed at startup"
    );
    assert!(
        kept_artifact.exists(),
        "referenced Artifact file is retained"
    );
    assert!(
        artifact_noncanonical.exists(),
        "non-canonical files are outside reconciliation scope"
    );
    assert!(
        !orphan_archive.exists(),
        "unreferenced canonical Archive file is removed at startup"
    );
    assert!(
        !archive_temp.exists(),
        "abandoned Archive upload temp is removed at startup"
    );
    assert!(kept_archive.exists(), "referenced Archive file is retained");
    assert!(
        archive_noncanonical.exists(),
        "non-canonical Archive names are outside reconciliation scope"
    );

    let detail = client
        .get(format!("{base}/v1/tasks/{}", task.as_str()))
        .bearer_auth(ADMIN)
        .send()
        .await
        .unwrap();
    assert_eq!(detail.status().as_u16(), 200);
    let detail: serde_json::Value = detail.json().await.unwrap();
    assert_eq!(
        detail["task"]["deliverable"]["artifacts"][0]["id"],
        "art_kept"
    );

    let artifact = client
        .get(format!(
            "{base}/v1/tasks/{}/deliverable/artifacts/art_kept",
            task.as_str()
        ))
        .bearer_auth(ADMIN)
        .send()
        .await
        .unwrap();
    assert_eq!(artifact.status().as_u16(), 200);
    assert_eq!(artifact.bytes().await.unwrap().as_ref(), artifact_bytes);

    let archive = client
        .get(format!("{base}/v1/tasks/{}/archive", task.as_str()))
        .bearer_auth(ADMIN)
        .send()
        .await
        .unwrap();
    assert_eq!(archive.status().as_u16(), 200);
    assert_eq!(archive.bytes().await.unwrap().as_ref(), archive_raw);

    serve.abort();
    let _ = serve.await;
}
