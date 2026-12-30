//! Raw Harness stdout archive: authorized byte-exact download, retry-safe bounded upload,
//! checksum verification, empty stdout, and expiry that preserves the Task.

use std::io::Write;

use flate2::write::GzEncoder;
use flate2::Compression;

use crate::common::*;

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

async fn upload(
    hub: &Hub,
    credential: &str,
    connection: &str,
    id: &str,
    raw: &[u8],
) -> (u16, Value) {
    send(
        hub,
        credential,
        connection,
        id,
        gzip(raw),
        raw.len() as u64,
        protocol::sha256_hex(raw),
    )
    .await
}
async fn send(
    hub: &Hub,
    credential: &str,
    connection: &str,
    id: &str,
    bytes: Vec<u8>,
    raw_length: u64,
    raw_sha256: String,
) -> (u16, Value) {
    let res = reqwest::Client::new()
        .put(format!("{}/v1/worker/tasks/{id}/archive", hub.base))
        .query(&protocol::ArchiveMetadata {
            raw_length,
            raw_sha256,
        })
        .bearer_auth(credential)
        .header(protocol::CONNECTION_ID_HEADER, connection)
        .header("content-type", "application/octet-stream")
        .body(bytes)
        .send()
        .await
        .unwrap();
    (res.status().as_u16(), res.json().await.unwrap())
}

async fn get_bytes(hub: &Hub, path: &str, token: &str) -> (u16, Vec<u8>) {
    let response = reqwest::Client::new()
        .get(format!("{}{path}", hub.base))
        .bearer_auth(token)
        .send()
        .await
        .expect("archive request");
    let status = response.status().as_u16();
    (
        status,
        response.bytes().await.expect("archive body").to_vec(),
    )
}

/// Unknown events, malformed lines, and a missing final newline are preserved exactly.
const RAW: &[u8] = b"{\"type\":\"unknown\",\"nested\":{\"a\":1}}\nnot json\n{\"type\":\"result\"}";

#[tokio::test]
async fn an_authorized_download_reproduces_the_exact_stdout_bytes() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "archive")
        .await;
    let path = format!("/v1/tasks/{task_id}/archive");

    let mut short = gzip(RAW);
    short.truncate(short.len() / 2);
    assert_eq!(
        send(
            &hub,
            &credential,
            &connection,
            &task_id,
            short,
            RAW.len() as u64,
            protocol::sha256_hex(RAW)
        )
        .await
        .0,
        409
    );
    let confirmed = upload(&hub, &credential, &connection, &task_id, RAW).await;
    assert_eq!(confirmed.0, 200, "{}", confirmed.1);
    assert_eq!(confirmed.1["confirmed"], true);
    // A repeated upload is an idempotent duplicate and advertises no expiry.
    let again = upload(&hub, &credential, &connection, &task_id, RAW).await;
    assert_eq!(again.0, 200, "{}", again.1);
    assert_eq!(again.1["confirmed"], true);
    assert!(again.1.get("expiresAtMs").is_none());

    // Admin and the claiming Worker both receive the exact uncompressed bytes.
    for token in [ADMIN, credential.as_str()] {
        let (status, bytes) = get_bytes(&hub, &path, token).await;
        assert_eq!(status, 200);
        assert_eq!(bytes, RAW, "the download is parser-independent");
    }

    // A different Worker cannot see the archive; it is concealed as not found.
    let (_other_id, other_credential) = hub.pair().await;
    let (status, _) = get_bytes(&hub, &path, &other_credential).await;
    assert_eq!(
        status, 404,
        "archive access follows the full Task read boundary"
    );
}

#[tokio::test]
async fn a_checksum_mismatch_is_rejected_and_never_becomes_downloadable() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "bad-archive")
        .await;
    let wrong = send(
        &hub,
        &credential,
        &connection,
        &task_id,
        gzip(b"hello"),
        5,
        "0".repeat(64),
    )
    .await;
    assert_eq!(wrong.0, 409, "{}", wrong.1);
    assert_eq!(wrong.1["error"], "ArchiveVerificationFailed");
    let (status, _) = get_bytes(&hub, &format!("/v1/tasks/{task_id}/archive"), ADMIN).await;
    assert_eq!(status, 404, "an unverified archive is not downloadable");
}

#[tokio::test]
async fn empty_stdout_round_trips_as_zero_bytes() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "empty-archive")
        .await;
    let confirmed = upload(&hub, &credential, &connection, &task_id, b"").await;
    assert_eq!(confirmed.0, 200, "{}", confirmed.1);
    assert_eq!(confirmed.1["confirmed"], true);

    let (status, bytes) = get_bytes(&hub, &format!("/v1/tasks/{task_id}/archive"), ADMIN).await;
    assert_eq!(status, 200);
    assert!(bytes.is_empty(), "empty stdout downloads as zero bytes");
}

#[tokio::test]
async fn retention_sweeps_never_delete_the_archive_or_the_task() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "retained-archive")
        .await;
    let confirmed = upload(&hub, &credential, &connection, &task_id, b"x").await;
    assert_eq!(confirmed.0, 200, "{}", confirmed.1);

    // Sweep far past any former expiry: Hub retention must not delete Task archive data.
    hub.store()
        .prune_retained(
            0,
            0,
            std::path::PathBuf::from("/nonexistent-myrlet-artifacts"),
            0,
            i64::MAX / 2,
        )
        .await
        .expect("retention sweep");

    let (status, bytes) = get_bytes(&hub, &format!("/v1/tasks/{task_id}/archive"), ADMIN).await;
    assert_eq!(status, 200, "the confirmed archive is still downloadable");
    assert_eq!(bytes, b"x");
    let (status, task) = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(status, 200, "Hub retention never deletes the Task: {task}");
    assert_eq!(task["task"]["id"], task_id.as_str());
}

#[tokio::test]
async fn an_oversized_declared_archive_is_rejected_without_confirmation() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "oversized-archive")
        .await;
    let rejected = send(
        &hub,
        &credential,
        &connection,
        &task_id,
        gzip(b"small"),
        protocol::MAX_ARCHIVE_UNCOMPRESSED_BYTES + 1,
        protocol::sha256_hex(b"small"),
    )
    .await;
    assert_eq!(rejected.0, 413, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "ArchiveTooLarge");

    let (status, _) = get_bytes(&hub, &format!("/v1/tasks/{task_id}/archive"), ADMIN).await;
    assert_eq!(status, 404, "an oversized archive is never confirmed");
}

#[tokio::test]
async fn confirmed_archive_is_a_private_disk_file_and_retention_prunes_download() {
    use std::os::unix::fs::PermissionsExt;

    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "disk-archive")
        .await;
    let confirmed = upload(&hub, &credential, &connection, &task_id, b"disk bytes").await;
    assert_eq!(confirmed.0, 200, "{}", confirmed.1);

    let root = hub.store().archives_root().to_path_buf();
    let path = root.join(format!("{task_id}.gz"));
    let metadata = std::fs::metadata(&path).expect("archive file exists");
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);

    let pruned = hub
        .store()
        .prune_archives(root, 1, i64::MAX / 2)
        .await
        .expect("archive retention sweep");
    assert_eq!(pruned, 1);
    assert!(!path.exists(), "the archive file is deleted by retention");
    let (status, _) = get_bytes(&hub, &format!("/v1/tasks/{task_id}/archive"), ADMIN).await;
    assert_eq!(status, 404, "a pruned archive is not downloadable");

    let (status, task) = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(status, 200, "Task metadata is retained: {task}");
    assert_eq!(task["task"]["id"], task_id.as_str());
}

#[tokio::test]
async fn periodic_archive_retention_prunes_at_the_inclusive_boundary() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    let (mut socket, connection) = hub
        .connect_with_inventory(
            &worker_id,
            &credential,
            json!({
                "slots": 3,
                "capabilities": ["shell"],
                "executors": [{"kind": "claude", "models": []}],
            }),
        )
        .await;
    hub.approve(&worker_id).await;

    let mut tasks = Vec::new();
    for (index, key) in [
        "retention-old-archive",
        "retention-boundary-archive",
        "retention-younger-archive",
    ]
    .into_iter()
    .enumerate()
    {
        let task = queued_task(&hub, key, key).await;
        let wakeup = read_frame(&mut socket).await;
        assert_eq!(wakeup["payload"]["taskId"], task);
        let claim = json!({ "taskId": task, "slotId": format!("slot-{}", index + 1) }).to_string();
        let (status, claimed) = hub
            .post_worker("/v1/worker/claim", &credential, &connection, &claim)
            .await;
        assert_eq!(status, 200, "{}", claimed);
        tasks.push(task);
    }
    let (old_task, boundary_task, younger_task) = (&tasks[0], &tasks[1], &tasks[2]);

    for (task, bytes) in [
        (old_task, b"old".as_slice()),
        (boundary_task, b"boundary".as_slice()),
        (younger_task, b"younger".as_slice()),
    ] {
        let confirmed = upload(&hub, &credential, &connection, task, bytes).await;
        assert_eq!(confirmed.0, 200, "{}", confirmed.1);
    }

    let retention_ms = 10_000;
    let now_ms = 1_800_000_000_000_i64;
    let cutoff_ms = now_ms - retention_ms;
    hub.store()
        .execute_test_sql(format!(
            "UPDATE task_archives SET confirmed_at_ms = CASE task_id \
             WHEN '{old_task}' THEN {} \
             WHEN '{boundary_task}' THEN {cutoff_ms} \
             ELSE {} END",
            cutoff_ms - 1,
            cutoff_ms + 1,
        ))
        .await
        .unwrap();

    let archives_root = hub.store().archives_root().to_path_buf();
    let artifacts_root = archives_root.parent().unwrap().join("artifacts");
    let sweep = hub
        .store()
        .prune_retained_with_archive(
            0,
            0,
            artifacts_root,
            0,
            archives_root.clone(),
            Some(retention_ms),
            now_ms,
        )
        .await
        .unwrap();
    assert_eq!(
        sweep.archives, 2,
        "the exact retention boundary is eligible while one millisecond younger is not"
    );

    for task_id in [old_task, boundary_task] {
        let path = archives_root.join(format!("{task_id}.gz"));
        assert!(!path.exists(), "expired archive file is removed");
        let (status, _) = get_bytes(&hub, &format!("/v1/tasks/{task_id}/archive"), ADMIN).await;
        assert_eq!(status, 404);
        let (status, task) = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
        assert_eq!(
            status, 200,
            "Task metadata survives archive pruning: {task}"
        );
    }
    let younger_path = archives_root.join(format!("{younger_task}.gz"));
    assert!(younger_path.exists());
    let (status, bytes) =
        get_bytes(&hub, &format!("/v1/tasks/{younger_task}/archive"), ADMIN).await;
    assert_eq!(status, 200);
    assert_eq!(bytes, b"younger");
}

#[tokio::test]
async fn an_archive_that_expands_past_the_uncompressed_bound_is_rejected() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "archive-bomb")
        .await;

    // The compressed stream is tiny, but it inflates past the fixed 128 MiB bound while the
    // declaration itself stays at the boundary.
    let chunk = vec![0u8; 1024 * 1024];
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    for _ in 0..129 {
        encoder.write_all(&chunk).unwrap();
    }
    let compressed = encoder.finish().unwrap();
    assert!(
        compressed.len() < 2 * 1024 * 1024,
        "compressed test stream must stay under the compressed bound"
    );
    let rejected = send(
        &hub,
        &credential,
        &connection,
        &task_id,
        compressed,
        protocol::MAX_ARCHIVE_UNCOMPRESSED_BYTES,
        "0".repeat(64),
    )
    .await;
    assert_eq!(rejected.0, 409, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "ArchiveVerificationFailed");
    let (status, _) = get_bytes(&hub, &format!("/v1/tasks/{task_id}/archive"), ADMIN).await;
    assert_eq!(
        status, 404,
        "an over-expanded archive is never downloadable"
    );

    let staging = hub.state.as_ref().unwrap().config.home.hub_archives_dir();
    assert!(
        !std::fs::read_dir(&staging).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".myrlet-upload-")
        }),
        "a rejected archive leaves no private staging file"
    );
}

#[tokio::test]
async fn a_mismatched_archive_retry_cannot_replace_confirmed_bytes() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "archive-retry")
        .await;

    let confirmed = upload(&hub, &credential, &connection, &task_id, RAW).await;
    assert_eq!(confirmed.0, 200, "{}", confirmed.1);

    // A valid gzip stream with the declared uncompressed length but different bytes fails
    // the digest check without replacing the confirmed archive.
    let mut altered = RAW.to_vec();
    altered[0] ^= 0xff;
    assert_eq!(altered.len(), RAW.len());
    assert_ne!(altered, RAW);
    let retry = send(
        &hub,
        &credential,
        &connection,
        &task_id,
        gzip(&altered),
        RAW.len() as u64,
        protocol::sha256_hex(RAW),
    )
    .await;
    assert_eq!(retry.0, 409, "{}", retry.1);
    assert_eq!(retry.1["error"], "ArchiveVerificationFailed");

    let (status, bytes) = get_bytes(&hub, &format!("/v1/tasks/{task_id}/archive"), ADMIN).await;
    assert_eq!(status, 200);
    assert_eq!(bytes, RAW, "the confirmed archive remains byte-exact");
}
