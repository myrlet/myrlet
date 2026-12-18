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
