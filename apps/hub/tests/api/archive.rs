//! Raw Harness stdout archive: authorized byte-exact download, retry-safe bounded upload,
//! checksum verification, empty stdout, and expiry that preserves the Task.

use std::io::Write;

use base64::Engine;
use flate2::write::GzEncoder;
use flate2::Compression;

use crate::common::*;

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

async fn upload_chunk(
    hub: &Hub,
    credential: &str,
    connection: &str,
    task_id: &str,
    offset: u64,
    chunk: &[u8],
) -> (u16, Value) {
    let body = json!({
        "offset": offset,
        "dataBase64": base64::engine::general_purpose::STANDARD.encode(chunk),
    })
    .to_string();
    hub.post_worker(
        &format!("/v1/worker/tasks/{task_id}/archive/chunks"),
        credential,
        connection,
        &body,
    )
    .await
}

async fn finalize(
    hub: &Hub,
    credential: &str,
    connection: &str,
    task_id: &str,
    raw: &[u8],
) -> (u16, Value) {
    let body = json!({
        "rawLength": raw.len(),
        "rawSha256": myrlet_protocol::sha256_hex(raw),
    })
    .to_string();
    hub.post_worker(
        &format!("/v1/worker/tasks/{task_id}/archive/finalize"),
        credential,
        connection,
        &body,
    )
    .await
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

    // An interrupted transfer: upload the first chunk twice, then resume at its offset.
    let compressed = gzip(RAW);
    let split = compressed.len() / 2;
    let first = upload_chunk(
        &hub,
        &credential,
        &connection,
        &task_id,
        0,
        &compressed[..split],
    )
    .await;
    assert_eq!(first.0, 200, "{}", first.1);
    assert_eq!(first.1["receivedBytes"], split);
    let repeated = upload_chunk(
        &hub,
        &credential,
        &connection,
        &task_id,
        0,
        &compressed[..split],
    )
    .await;
    assert_eq!(repeated.0, 200, "{}", repeated.1);
    assert_eq!(repeated.1["receivedBytes"], split);
    let resumed = upload_chunk(
        &hub,
        &credential,
        &connection,
        &task_id,
        split as u64,
        &compressed[split..],
    )
    .await;
    assert_eq!(resumed.0, 200, "{}", resumed.1);
    assert_eq!(resumed.1["receivedBytes"], compressed.len());

    let confirmed = finalize(&hub, &credential, &connection, &task_id, RAW).await;
    assert_eq!(confirmed.0, 200, "{}", confirmed.1);
    assert_eq!(confirmed.1["confirmed"], true);
    // A repeated finalization is an idempotent duplicate and advertises no expiry.
    let again = finalize(&hub, &credential, &connection, &task_id, RAW).await;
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
    let compressed = gzip(b"hello");
    let uploaded = upload_chunk(&hub, &credential, &connection, &task_id, 0, &compressed).await;
    assert_eq!(uploaded.0, 200, "{}", uploaded.1);

    let body = json!({
        "rawLength": 5,
        "rawSha256": "0".repeat(64),
    })
    .to_string();
    let wrong = hub
        .post_worker(
            &format!("/v1/worker/tasks/{task_id}/archive/finalize"),
            &credential,
            &connection,
            &body,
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
    let compressed = gzip(b"");
    let uploaded = upload_chunk(&hub, &credential, &connection, &task_id, 0, &compressed).await;
    assert_eq!(uploaded.0, 200, "{}", uploaded.1);
    let confirmed = finalize(&hub, &credential, &connection, &task_id, b"").await;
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
    let compressed = gzip(b"x");
    upload_chunk(&hub, &credential, &connection, &task_id, 0, &compressed).await;
    let confirmed = finalize(&hub, &credential, &connection, &task_id, b"x").await;
    assert_eq!(confirmed.0, 200, "{}", confirmed.1);

    // Sweep far past any former expiry: Hub retention must not delete Task archive data.
    hub.store()
        .prune_retained(
            10_000,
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
async fn a_conflicting_offset_zero_prefix_is_replaced_and_converges() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "conflicting-archive")
        .await;

    let first = b"the first attempt";
    let second = b"a completely different second attempt";
    let first_upload =
        upload_chunk(&hub, &credential, &connection, &task_id, 0, &gzip(first)).await;
    assert_eq!(first_upload.0, 200, "{}", first_upload.1);

    // Offset zero is authoritative for an unconfirmed prefix, so a changed or corrupt partial
    // stream is replaced instead of conflicting forever.
    let replaced = upload_chunk(&hub, &credential, &connection, &task_id, 0, &gzip(second)).await;
    assert_eq!(replaced.0, 200, "{}", replaced.1);
    assert_eq!(replaced.1["receivedBytes"], gzip(second).len());

    let confirmed = finalize(&hub, &credential, &connection, &task_id, second).await;
    assert_eq!(confirmed.0, 200, "{}", confirmed.1);
    assert_eq!(confirmed.1["confirmed"], true);

    let (status, bytes) = get_bytes(&hub, &format!("/v1/tasks/{task_id}/archive"), ADMIN).await;
    assert_eq!(status, 200);
    assert_eq!(bytes, second);
}

#[tokio::test]
async fn an_oversized_declared_archive_is_rejected_without_confirmation() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "oversized-archive")
        .await;
    let uploaded = upload_chunk(&hub, &credential, &connection, &task_id, 0, &gzip(b"small")).await;
    assert_eq!(uploaded.0, 200, "{}", uploaded.1);

    let body = json!({
        "rawLength": myrlet_protocol::MAX_ARCHIVE_UNCOMPRESSED_BYTES + 1,
        "rawSha256": myrlet_protocol::sha256_hex(b"small"),
    })
    .to_string();
    let rejected = hub
        .post_worker(
            &format!("/v1/worker/tasks/{task_id}/archive/finalize"),
            &credential,
            &connection,
            &body,
        )
        .await;
    assert_eq!(rejected.0, 413, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "ArchiveTooLarge");

    let (status, _) = get_bytes(&hub, &format!("/v1/tasks/{task_id}/archive"), ADMIN).await;
    assert_eq!(status, 404, "an oversized archive is never confirmed");
}

#[tokio::test]
async fn an_oversized_chunk_is_rejected_before_storage() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "oversized-chunk")
        .await;
    let bytes = vec![b'z'; myrlet_protocol::MAX_ARCHIVE_CHUNK_BYTES + 1];
    let rejected = upload_chunk(&hub, &credential, &connection, &task_id, 0, &bytes).await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");
}
