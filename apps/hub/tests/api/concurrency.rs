//! HTTP ingress concurrency regressions.

use std::io::Write;
use std::time::Duration;

use flate2::write::GzEncoder;
use flate2::Compression;
use futures::StreamExt;
use protocol::{ArchiveMetadata, ArtifactRegistrationRequest, CONNECTION_ID_HEADER};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;

use crate::common::{self, Hub, ADMIN};

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

async fn upload_artifact(
    hub: &Hub,
    credential: &str,
    connection: &str,
    task_id: &str,
    artifact_id: &str,
    bytes: &[u8],
) -> u16 {
    let meta: ArtifactRegistrationRequest = serde_json::from_value(serde_json::json!({
        "name": "large.bin",
        "mediaType": "application/octet-stream",
        "sizeBytes": bytes.len(),
        "sha256": protocol::sha256_hex(bytes),
    }))
    .unwrap();
    reqwest::Client::new()
        .put(format!(
            "{}/v1/worker/tasks/{task_id}/deliverable/artifacts/{artifact_id}",
            hub.base
        ))
        .query(&meta)
        .header("content-type", "application/octet-stream")
        .header(CONNECTION_ID_HEADER, connection)
        .bearer_auth(credential)
        .body(bytes.to_vec())
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

async fn upload_archive(
    hub: &Hub,
    credential: &str,
    connection: &str,
    task_id: &str,
    raw: &[u8],
) -> u16 {
    reqwest::Client::new()
        .put(format!("{}/v1/worker/tasks/{task_id}/archive", hub.base))
        .query(&ArchiveMetadata {
            raw_length: raw.len() as u64,
            raw_sha256: protocol::sha256_hex(raw),
        })
        .header("content-type", "application/octet-stream")
        .header(CONNECTION_ID_HEADER, connection)
        .bearer_auth(credential)
        .body(gzip(raw))
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

/// Start one download and read only its response headers, leaving the body undrained.
async fn stall_download(hub: &Hub, path: &str) -> tokio::net::TcpStream {
    let address = hub.base.strip_prefix("http://").expect("loopback hub base");
    let socket = tokio::net::TcpSocket::new_v4().expect("create download socket");
    socket
        .set_recv_buffer_size(4 * 1024)
        .expect("shrink the client receive buffer");
    let mut stream = socket
        .connect(address.parse().expect("loopback address"))
        .await
        .expect("connect for download");
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {ADMIN}\r\n\
         Connection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();

    let mut headers = Vec::new();
    let mut buffer = [0u8; 1024];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !headers.windows(4).any(|window| window == b"\r\n\r\n") {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let read = tokio::time::timeout(remaining, stream.read(&mut buffer))
            .await
            .expect("download headers timed out")
            .expect("read download headers");
        assert!(read > 0, "connection closed before response headers");
        headers.extend_from_slice(&buffer[..read]);
        assert!(
            headers.len() <= 16 * 1024,
            "response headers exceeded bound"
        );
    }
    let header_end = headers
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap();
    let head = std::str::from_utf8(&headers[..header_end]).unwrap();
    assert!(
        head.starts_with("HTTP/1.1 200 "),
        "download did not start: {head}"
    );
    stream
}

async fn wait_for_transfer_permits(hub: &Hub, expected: usize) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while hub.state().transfer_permits.available_permits() != expected {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "download permits stayed at {}, expected {expected}",
            hub.state().transfer_permits.available_permits()
        )
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stalled_download_bodies_hold_only_the_transfer_pool() {
    let hub = common::start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "download-pool")
        .await;

    // Larger than the loopback socket buffers so an unread response body keeps its permit.
    let artifact_bytes = vec![0xA5; 4 * 1024 * 1024];
    assert_eq!(
        upload_artifact(
            &hub,
            &credential,
            &connection,
            &task_id,
            "art_large",
            &artifact_bytes,
        )
        .await,
        200
    );
    let archive_raw = vec![0u8; 4 * 1024 * 1024];
    assert_eq!(
        upload_archive(&hub, &credential, &connection, &task_id, &archive_raw).await,
        200
    );

    let command_capacity = hub.state().command_permits.available_permits();
    let artifact_path = format!("/v1/tasks/{task_id}/deliverable/artifacts/art_large");
    let archive_path = format!("/v1/tasks/{task_id}/archive");
    let paths = [
        artifact_path.as_str(),
        artifact_path.as_str(),
        archive_path.as_str(),
        archive_path.as_str(),
    ];
    let mut stalled = Vec::new();
    for (index, path) in paths.into_iter().enumerate() {
        stalled.push(stall_download(&hub, path).await);
        wait_for_transfer_permits(&hub, 3 - index).await;
    }
    assert_eq!(
        hub.state().transfer_permits.available_permits(),
        0,
        "both artifact and archive streams share the fixed transfer pool"
    );
    assert_eq!(
        hub.state().command_permits.available_permits(),
        command_capacity,
        "streaming download bodies must not consume command permits"
    );

    let (status, task) = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(status, 200, "ordinary commands stay available: {task}");
    let upload = || {
        upload_artifact(
            &hub,
            &credential,
            &connection,
            &task_id,
            "art_retry",
            b"small",
        )
    };
    assert_eq!(upload().await, 503, "stalled downloads also bound uploads");

    let refused = reqwest::Client::new()
        .get(format!("{}{artifact_path}", hub.base))
        .bearer_auth(ADMIN)
        .send()
        .await
        .unwrap();
    assert_eq!(
        refused.status().as_u16(),
        503,
        "a fifth concurrent download is refused while four bodies are live"
    );

    drop(stalled);
    wait_for_transfer_permits(&hub, 4).await;
    assert_eq!(upload().await, 200, "retry after transfers drain");
    let downloaded = reqwest::Client::new()
        .get(format!(
            "{}/v1/tasks/{task_id}/deliverable/artifacts/art_retry",
            hub.base
        ))
        .bearer_auth(ADMIN)
        .send()
        .await
        .unwrap();
    assert_eq!(downloaded.status().as_u16(), 200);
    assert_eq!(downloaded.bytes().await.unwrap().as_ref(), b"small");
    assert_eq!(
        hub.state().command_permits.available_permits(),
        command_capacity
    );
}

#[tokio::test]
async fn slow_authenticated_bodies_do_not_hold_command_permits() {
    let hub = common::start().await;
    let capacity = hub.state().command_permits.available_permits();
    let held = hub
        .state()
        .command_permits
        .clone()
        .try_acquire_many_owned((capacity - 1) as u32)
        .expect("leave one command permit available");
    assert_eq!(hub.state().command_permits.available_permits(), 1);

    let (waiting_tx, waiting_rx) = oneshot::channel();
    let (finish_tx, finish_rx) = oneshot::channel();
    let first = futures::stream::once(async {
        Ok::<_, std::io::Error>(b"{\"title\":\"slow authenticated body\",\"prompt\":".to_vec())
    });
    let rest = futures::stream::once(async move {
        let _ = waiting_tx.send(());
        let _ = finish_rx.await;
        Ok::<_, std::io::Error>(b"\"ok\"}".to_vec())
    });
    let body = reqwest::Body::wrap_stream(first.chain(rest));

    let url = format!("{}/v1/tasks", hub.base);
    let slow = tokio::spawn(async move {
        let response = reqwest::Client::new()
            .post(url)
            .bearer_auth(ADMIN)
            .header("Idempotency-Key", "slow-authenticated-body")
            .body(body)
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        let body = response.json().await.unwrap_or(serde_json::Value::Null);
        (status, body)
    });

    tokio::time::timeout(Duration::from_secs(5), waiting_rx)
        .await
        .expect("the handler reached the remainder of the body")
        .unwrap();
    assert!(
        !slow.is_finished(),
        "the request must remain pending until its body completes"
    );
    assert_eq!(
        hub.state().command_permits.available_permits(),
        1,
        "a slow authenticated body must not take a command permit"
    );

    let (status, body) = hub.get_admin("/v1/spaces").await;
    assert_eq!(
        status, 200,
        "an unrelated command must still use the last permit: {body}"
    );
    assert_eq!(hub.state().command_permits.available_permits(), 1);

    finish_tx.send(()).unwrap();
    let (status, body) = tokio::time::timeout(Duration::from_secs(5), slow)
        .await
        .expect("the slow request completed after its body finished")
        .expect("the slow request task did not panic");
    assert_eq!(status, 201, "{body}");
    assert_eq!(hub.state().command_permits.available_permits(), 1);

    drop(held);
    assert_eq!(hub.state().command_permits.available_permits(), capacity);
}
