//! Online backup capture stays consistent while Artifact and Archive uploads are in flight.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use protocol::{LocalAdminCommand, CONNECTION_ID_HEADER};
use rusqlite::{Connection, OptionalExtension};
use tokio::sync::oneshot;

#[path = "common/mod.rs"]
mod common;

use common::{Hub, ADMIN};

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

struct Pause {
    entered: Option<oneshot::Receiver<()>>,
    release: Arc<(Mutex<bool>, Condvar)>,
}

impl Pause {
    fn install() -> (Arc<dyn Fn() + Send + Sync>, Self) {
        let (entered_tx, entered_rx) = oneshot::channel();
        let entered = Arc::new(Mutex::new(Some(entered_tx)));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let release_hook = Arc::clone(&release);
        let hook = Arc::new(move || {
            if let Some(tx) = entered
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
            {
                let _ = tx.send(());
            }
            let (lock, cvar) = &*release_hook;
            let guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = cvar.wait_timeout_while(guard, Duration::from_secs(10), |done| !*done);
        });
        (
            hook,
            Self {
                entered: Some(entered_rx),
                release,
            },
        )
    }

    async fn wait_entered(&mut self) {
        tokio::time::timeout(
            Duration::from_secs(5),
            self.entered.take().expect("entry signal consumed once"),
        )
        .await
        .expect("upload never entered its file-I/O phase")
        .expect("upload entry signal");
    }

    fn release(&self) {
        let (lock, cvar) = &*self.release;
        *lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        cvar.notify_all();
    }
}

async fn upload_artifact(
    base: &str,
    credential: &str,
    connection: &str,
    task_id: &str,
    artifact_id: &str,
    bytes: Vec<u8>,
) -> (u16, serde_json::Value) {
    let meta: protocol::ArtifactRegistrationRequest = serde_json::from_value(serde_json::json!({
        "name": "report.bin",
        "mediaType": "application/octet-stream",
        "sizeBytes": bytes.len(),
        "sha256": protocol::sha256_hex(&bytes),
    }))
    .unwrap();
    let response = reqwest::Client::new()
        .put(format!(
            "{base}/v1/worker/tasks/{task_id}/deliverable/artifacts/{artifact_id}"
        ))
        .query(&meta)
        .header("content-type", "application/octet-stream")
        .header(CONNECTION_ID_HEADER, connection)
        .bearer_auth(credential)
        .body(bytes)
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    (
        status,
        response.json().await.unwrap_or(serde_json::Value::Null),
    )
}

async fn upload_archive(
    base: &str,
    credential: &str,
    connection: &str,
    task_id: &str,
    compressed: Vec<u8>,
    raw_length: u64,
    raw_sha256: String,
) -> (u16, serde_json::Value) {
    let response = reqwest::Client::new()
        .put(format!("{base}/v1/worker/tasks/{task_id}/archive"))
        .query(&protocol::ArchiveMetadata {
            raw_length,
            raw_sha256,
        })
        .header("content-type", "application/octet-stream")
        .header(CONNECTION_ID_HEADER, connection)
        .bearer_auth(credential)
        .body(compressed)
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    (
        status,
        response.json().await.unwrap_or(serde_json::Value::Null),
    )
}

fn tar_entries(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let bytes = std::fs::read(path).unwrap();
    let decoder = GzDecoder::new(bytes.as_slice());
    let mut archive = tar::Archive::new(decoder);
    let mut entries = BTreeMap::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        entries.insert(path, bytes);
    }
    entries
}

fn download_url(base: &str, path: &str) -> String {
    format!("{base}{path}")
}

async fn download(base: &str, path: &str) -> (u16, Vec<u8>) {
    let response = reqwest::Client::new()
        .get(download_url(base, path))
        .bearer_auth(ADMIN)
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    (status, response.bytes().await.unwrap().to_vec())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn online_backup_stays_consistent_while_uploads_are_in_flight() {
    let hub: Hub = common::start_file_backed().await;

    // A publish holds the publishing Worker's connection fence, so two Workers let two
    // uploads pause in their private file-I/O phases at the same time.
    let (worker_a, credential_a) = hub.pair().await;
    let (mut socket_a, connection_a) = hub.connect(&worker_a, &credential_a).await;
    hub.approve(&worker_a).await;
    let task_a = hub
        .claim_one(&mut socket_a, &credential_a, &connection_a, "backup-a")
        .await;
    let (worker_b, credential_b) = hub.pair().await;
    let (mut socket_b, connection_b) = hub.connect(&worker_b, &credential_b).await;
    hub.approve(&worker_b).await;
    let task_b = hub
        .claim_one(&mut socket_b, &credential_b, &connection_b, "backup-b")
        .await;

    let done_artifact = b"confirmed artifact bytes".to_vec();
    let (status, body) = upload_artifact(
        &hub.base,
        &credential_a,
        &connection_a,
        &task_a,
        "art_done",
        done_artifact.clone(),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    let done_archive_raw = b"confirmed archive bytes".to_vec();
    let done_archive_compressed = gzip(&done_archive_raw);
    let (status, body) = upload_archive(
        &hub.base,
        &credential_a,
        &connection_a,
        &task_a,
        done_archive_compressed.clone(),
        done_archive_raw.len() as u64,
        protocol::sha256_hex(&done_archive_raw),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    let (artifact_hook, mut artifact_pause) = Pause::install();
    let (archive_hook, mut archive_pause) = Pause::install();
    store::test_support::set_artifact_io_hook(artifact_hook);
    store::test_support::set_archive_io_hook(archive_hook);

    let pending_artifact = b"pending artifact bytes".to_vec();
    let artifact_upload = tokio::spawn({
        let base = hub.base.clone();
        let credential = credential_a.clone();
        let connection = connection_a.clone();
        let task_id = task_a.clone();
        let bytes = pending_artifact.clone();
        async move {
            upload_artifact(
                &base,
                &credential,
                &connection,
                &task_id,
                "art_pending",
                bytes,
            )
            .await
        }
    });

    let pending_archive_raw = b"pending archive bytes".to_vec();
    let pending_archive_compressed = gzip(&pending_archive_raw);
    let archive_upload = tokio::spawn({
        let base = hub.base.clone();
        let credential = credential_b.clone();
        let connection = connection_b.clone();
        let task_id = task_b.clone();
        let compressed = pending_archive_compressed.clone();
        let raw_length = pending_archive_raw.len() as u64;
        let raw_sha256 = protocol::sha256_hex(&pending_archive_raw);
        async move {
            upload_archive(
                &base,
                &credential,
                &connection,
                &task_id,
                compressed,
                raw_length,
                raw_sha256,
            )
            .await
        }
    });

    artifact_pause.wait_entered().await;
    archive_pause.wait_entered().await;
    assert!(
        std::fs::read_dir(hub.state().config.home.hub_artifacts_dir())
            .unwrap()
            .any(|entry| entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".myrlet-upload-"))
    );
    assert!(
        std::fs::read_dir(hub.state().config.home.hub_archives_dir())
            .unwrap()
            .any(|entry| entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".myrlet-upload-"))
    );

    let output = hub.state().config.home.root().join("backup.tar.gz");
    let (reply, events) = hub
        .store()
        .run_local_admin(
            LocalAdminCommand::Backup {
                output: output.to_string_lossy().into_owned(),
            },
            protocol::now_ms(),
        )
        .await
        .unwrap();
    assert!(events.is_empty());
    assert!(reply.ok, "backup failed: {reply:?}");
    assert!(reply.backup.is_some());

    let entries = tar_entries(&output);
    assert_eq!(
        entries
            .get(&format!("artifacts/{task_a}/art_done"))
            .map(Vec::as_slice),
        Some(done_artifact.as_slice()),
        "confirmed Artifact bytes are captured"
    );
    assert_eq!(
        entries
            .get(&format!("archives/{task_a}.gz"))
            .map(Vec::as_slice),
        Some(done_archive_compressed.as_slice()),
        "confirmed Archive bytes are captured"
    );
    assert!(
        !entries.keys().any(|path| path.contains(".myrlet-upload-")),
        "in-flight staging files are excluded: {:?}",
        entries.keys().collect::<Vec<_>>()
    );
    assert!(
        !entries.contains_key(&format!("artifacts/{task_a}/art_pending")),
        "a paused Artifact install is not captured as confirmed content"
    );
    assert!(
        !entries.contains_key(&format!("archives/{task_b}.gz")),
        "a paused Archive install is not captured before publication"
    );

    let manifest: serde_json::Value = serde_json::from_slice(&entries["manifest.json"]).unwrap();
    let listed: BTreeSet<String> = manifest["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap().to_string())
        .collect();
    let archived: BTreeSet<String> = entries
        .keys()
        .filter(|path| path.as_str() != "manifest.json")
        .cloned()
        .collect();
    assert_eq!(listed, archived);
    for file in manifest["files"].as_array().unwrap() {
        let path = file["path"].as_str().unwrap();
        let bytes = &entries[path];
        assert_eq!(file["sizeBytes"], bytes.len() as u64, "{path}");
        assert_eq!(file["sha256"], protocol::sha256_hex(bytes), "{path}");
    }

    let snapshot_dir = tempfile::tempdir().unwrap();
    let snapshot = snapshot_dir.path().join("hub.sqlite");
    std::fs::write(&snapshot, &entries["hub.sqlite"]).unwrap();
    let conn = Connection::open(&snapshot).unwrap();
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    let artifact_confirmed = |task_id: &str, artifact_id: &str| -> Option<Option<i64>> {
        conn.query_row(
            "SELECT confirmed_at_ms FROM task_artifacts \
             WHERE task_id=?1 AND artifact_id=?2",
            rusqlite::params![task_id, artifact_id],
            |row| row.get::<_, Option<i64>>(0),
        )
        .optional()
        .unwrap()
    };
    assert!(
        artifact_confirmed(&task_a, "art_done").is_some_and(|confirmed| confirmed.is_some()),
        "the snapshot contains the confirmed Artifact row"
    );
    assert_eq!(
        artifact_confirmed(&task_a, "art_pending"),
        Some(None),
        "a paused Artifact publication is only a durable unconfirmed intent"
    );
    let archive_row_exists = |task_id: &str| -> bool {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_archives WHERE task_id=?1)",
            [task_id],
            |row| row.get::<_, bool>(0),
        )
        .unwrap()
    };
    assert!(archive_row_exists(&task_a));
    assert!(!archive_row_exists(&task_b));

    artifact_pause.release();
    archive_pause.release();
    let (status, body) = artifact_upload.await.expect("artifact upload task");
    assert_eq!(status, 200, "{body}");
    let (status, body) = archive_upload.await.expect("archive upload task");
    assert_eq!(status, 200, "{body}");

    assert_eq!(
        download(
            &hub.base,
            &format!("/v1/tasks/{task_a}/deliverable/artifacts/art_pending"),
        )
        .await,
        (200, pending_artifact)
    );
    assert_eq!(
        download(&hub.base, &format!("/v1/tasks/{task_b}/archive")).await,
        (200, pending_archive_raw)
    );
}
