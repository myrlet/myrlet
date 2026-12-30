//! Deliverable Artifact upload/download and Link writes over the Hub HTTP surface.

use reqwest::Client;

use crate::common::*;

const BYTES: &[u8] = b"artifact bytes for the authorized download\n";

fn metadata(name: &str, bytes: &[u8]) -> String {
    serde_json::json!({
        "name": name,
        "mediaType": "text/plain",
        "sizeBytes": bytes.len(),
        "sha256": protocol::sha256_hex(bytes),
    })
    .to_string()
}

async fn put_artifact(
    hub: &Hub,
    credential: &str,
    connection: &str,
    task_id: &str,
    artifact_id: &str,
    body: &str,
) -> (u16, serde_json::Value) {
    let meta: protocol::ArtifactRegistrationRequest = serde_json::from_str(body).unwrap();
    let bytes: &[u8] = if meta.size_bytes == 0 { &[] } else { BYTES };
    put_artifact_bytes(
        hub,
        credential,
        connection,
        task_id,
        artifact_id,
        body,
        bytes,
    )
    .await
}

async fn put_artifact_bytes(
    hub: &Hub,
    credential: &str,
    connection: &str,
    task_id: &str,
    artifact_id: &str,
    body: &str,
    bytes: &[u8],
) -> (u16, serde_json::Value) {
    let meta: protocol::ArtifactRegistrationRequest = serde_json::from_str(body).unwrap();
    let response = Client::new()
        .put(format!(
            "{}/v1/worker/tasks/{task_id}/deliverable/artifacts/{artifact_id}",
            hub.base
        ))
        .query(&meta)
        .header("content-type", "application/octet-stream")
        .header(protocol::CONNECTION_ID_HEADER, connection)
        .bearer_auth(credential)
        .body(bytes.to_vec())
        .send()
        .await
        .unwrap();
    (response.status().as_u16(), response.json().await.unwrap())
}

async fn download(hub: &Hub, task_id: &str, artifact_id: &str, token: &str) -> (u16, Vec<u8>) {
    let response = Client::new()
        .get(format!(
            "{}/v1/tasks/{task_id}/deliverable/artifacts/{artifact_id}",
            hub.base
        ))
        .bearer_auth(token)
        .send()
        .await
        .expect("artifact download");
    let status = response.status().as_u16();
    (
        status,
        response.bytes().await.expect("artifact body").to_vec(),
    )
}

#[tokio::test]
async fn artifact_upload_confirms_and_downloads_with_task_read_authorization() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "artifact")
        .await;

    let registered = put_artifact(
        &hub,
        &credential,
        &connection,
        &task_id,
        "art_download",
        &metadata("report.txt", BYTES),
    )
    .await;
    assert_eq!(registered.0, 200, "{}", registered.1);
    assert_eq!(registered.1["confirmed"], true);
    let mismatch = put_artifact(
        &hub,
        &credential,
        &connection,
        &task_id,
        "art_bad",
        &metadata("report.txt", &vec![0; BYTES.len()]),
    )
    .await;
    assert_eq!(mismatch.0, 409);
    assert_eq!(mismatch.1["error"], "ArtifactVerificationFailed");
    assert_eq!(download(&hub, &task_id, "art_bad", ADMIN).await.0, 404);
    // Owner/Admin and the claiming Worker may download the exact bytes.
    for token in [ADMIN, credential.as_str()] {
        let (status, bytes) = download(&hub, &task_id, "art_download", token).await;
        assert_eq!(status, 200, "{token}");
        assert_eq!(bytes, BYTES);
    }
    // A Worker that did not claim this Task sees `404`, never the bytes.
    let (_other_worker, other_credential) = hub.pair().await;
    let (status, _) = download(&hub, &task_id, "art_download", &other_credential).await;
    assert_eq!(status, 404, "an unrelated Worker cannot read the Task");

    let (_, task) = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    let artifacts = task["task"]["deliverable"]["artifacts"].as_array().unwrap();
    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0]["id"], "art_download");
    assert_eq!(artifacts[0]["name"], "report.txt");
    assert_eq!(artifacts[0]["sizeBytes"], BYTES.len());

    // Deletion removes only the requested Artifact.
    let (status, _) = hub
        .request_with(
            "DELETE",
            &format!("/v1/worker/tasks/{task_id}/deliverable/artifacts/art_download"),
            Some(&credential),
            None,
            None,
            Some(&connection),
        )
        .await;
    assert_eq!(status, 204);
    let (status, _) = download(&hub, &task_id, "art_download", ADMIN).await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn artifact_access_follows_space_grants_while_writes_stay_claimant_only() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"private","name":"Private"}"#),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    let (claimant_id, claimant_credential) = hub.pair().await;
    hub.approve(&claimant_id).await;
    let (_claimant_socket, claimant_connection) =
        hub.connect(&claimant_id, &claimant_credential).await;
    let (reader_id, reader_credential) = hub.pair().await;
    hub.approve(&reader_id).await;
    let (_reader_socket, reader_connection) = hub.connect(&reader_id, &reader_credential).await;
    for worker_id in [&claimant_id, &reader_id] {
        let grant = hub
            .request(
                "PUT",
                &format!("/v1/spaces/private/grants/{worker_id}"),
                Some(ADMIN),
                None,
                Some(r#"{"level":"collaborate"}"#),
            )
            .await;
        assert_eq!(grant.0, 200, "{}", grant.1);
    }

    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("private-artifact"),
            Some(r#"{"title":"Private artifact","prompt":"p","spaceId":"private"}"#),
        )
        .await;
    assert_eq!(task.0, 201, "{}", task.1);
    let task_id = task.1["task"]["id"].as_str().unwrap().to_string();
    let claim = hub
        .post_worker(
            "/v1/worker/claim",
            &claimant_credential,
            &claimant_connection,
            &claim_body(&task_id),
        )
        .await;
    assert_eq!(claim.0, 200, "{}", claim.1);
    let registered = put_artifact(
        &hub,
        &claimant_credential,
        &claimant_connection,
        &task_id,
        "art_private",
        &metadata("private.txt", BYTES),
    )
    .await;
    assert_eq!(registered.0, 200, "{}", registered.1);

    // Another Worker with a Space grant can read the Artifact, but no Space grant allows
    // it to mutate the accepted Deliverable.
    let (status, bytes) = download(&hub, &task_id, "art_private", &reader_credential).await;
    assert_eq!(status, 200);
    assert_eq!(bytes, BYTES);
    let foreign_write = put_artifact(
        &hub,
        &reader_credential,
        &reader_connection,
        &task_id,
        "art_foreign",
        &metadata("foreign.txt", BYTES),
    )
    .await;
    assert_eq!(foreign_write.0, 401, "{}", foreign_write.1);

    // Revoking the reader's grant conceals the Task and its Artifact as missing.
    let revoked = hub
        .delete_admin(&format!("/v1/spaces/private/grants/{reader_id}"))
        .await;
    assert_eq!(revoked.0, 200, "{}", revoked.1);
    assert_eq!(
        download(&hub, &task_id, "art_private", &reader_credential)
            .await
            .0,
        404
    );

    // A committed claim stays readable after its Space grant is revoked.
    let revoked = hub
        .delete_admin(&format!("/v1/spaces/private/grants/{claimant_id}"))
        .await;
    assert_eq!(revoked.0, 200, "{}", revoked.1);
    let (status, bytes) = download(&hub, &task_id, "art_private", &claimant_credential).await;
    assert_eq!(status, 200);
    assert_eq!(bytes, BYTES);
}

#[tokio::test]
async fn artifact_writes_require_the_claimant_and_current_connection() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "artifact-auth")
        .await;
    let (_other_worker, other_credential) = hub.pair().await;
    let (_other_socket, other_connection) = hub.connect(&_other_worker, &other_credential).await;

    let foreign = put_artifact(
        &hub,
        &other_credential,
        &other_connection,
        &task_id,
        "art_foreign",
        &metadata("x.txt", BYTES),
    )
    .await;
    assert_eq!(foreign.0, 401, "{}", foreign.1);
    let missing = "0000000000000000";
    let foreign_missing = put_artifact(
        &hub,
        &other_credential,
        &other_connection,
        missing,
        "art_foreign_missing",
        &metadata("x.txt", BYTES),
    )
    .await;
    assert_eq!(foreign_missing.0, 401, "{}", foreign_missing.1);
    for task in [task_id.as_str(), missing] {
        let path = format!(
            "/v1/worker/tasks/{task}/archive?rawLength=0&rawSha256={}",
            protocol::sha256_hex(b"")
        );
        let (status, body) = hub
            .request_with(
                "PUT",
                &path,
                Some(&other_credential),
                None,
                Some(""),
                Some(&other_connection),
            )
            .await;
        assert_eq!(status, 401, "archive {task}: {body}");
    }

    let stale = put_artifact(
        &hub,
        &credential,
        "conn_superseded",
        &task_id,
        "art_stale",
        &metadata("x.txt", BYTES),
    )
    .await;
    assert_eq!(stale.0, 409, "{}", stale.1);
    assert_eq!(stale.1["error"], "StaleWrite");

    // An invalid display name is `400 InvalidInput`.
    let invalid = put_artifact(
        &hub,
        &credential,
        &connection,
        &task_id,
        "art_invalid",
        &serde_json::json!({
            "name": "../escape.txt",
            "mediaType": null,
            "sizeBytes": 1,
            "sha256": protocol::sha256_hex(b"x"),
        })
        .to_string(),
    )
    .await;
    assert_eq!(invalid.0, 400, "{}", invalid.1);
    assert_eq!(invalid.1["error"], "InvalidInput");
}

#[tokio::test]
async fn links_register_and_remove_through_the_worker_surface() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "links")
        .await;
    let path = format!("/v1/worker/tasks/{task_id}/deliverable/links/lnk_1");
    let body = serde_json::json!({
        "title": "Pull request",
        "url": "https://github.com/acme/repo/pull/1",
    })
    .to_string();

    let (status, receipt) = hub
        .request_with(
            "PUT",
            &path,
            Some(&credential),
            None,
            Some(&body),
            Some(&connection),
        )
        .await;
    assert_eq!(status, 200, "{receipt}");
    assert_eq!(receipt["linkId"], "lnk_1");

    let (_, task) = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(
        task["task"]["deliverable"]["links"][0]["url"],
        "https://github.com/acme/repo/pull/1"
    );
    assert_eq!(
        task["task"]["deliverable"]["links"][0]["title"],
        "Pull request"
    );

    // A different URL under the same ID is `409 LinkConflict`.
    let conflicting =
        serde_json::json!({ "title": null, "url": "https://example.com" }).to_string();
    let (status, error) = hub
        .request_with(
            "PUT",
            &path,
            Some(&credential),
            None,
            Some(&conflicting),
            Some(&connection),
        )
        .await;
    assert_eq!(status, 409, "{error}");
    assert_eq!(error["error"], "LinkConflict");

    let (status, _) = hub
        .request_with(
            "DELETE",
            &path,
            Some(&credential),
            None,
            None,
            Some(&connection),
        )
        .await;
    assert_eq!(status, 204);
    let (_, task) = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(task["task"]["deliverable"]["links"], serde_json::json!([]));
}

#[tokio::test]
async fn zero_byte_artifact_publishes_and_downloads_empty_bytes() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "empty-artifact")
        .await;

    let registered = put_artifact(
        &hub,
        &credential,
        &connection,
        &task_id,
        "art_empty",
        &metadata("empty.txt", b""),
    )
    .await;
    assert_eq!(registered.0, 200, "{}", registered.1);
    assert_eq!(registered.1["confirmed"], true);
    let (status, bytes) = download(&hub, &task_id, "art_empty", ADMIN).await;
    assert_eq!(status, 200);
    assert!(
        bytes.is_empty(),
        "the empty Artifact has no bytes: {bytes:?}"
    );

    let (_, task) = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    let artifact = &task["task"]["deliverable"]["artifacts"][0];
    assert_eq!(artifact["name"], "empty.txt");
    assert_eq!(artifact["sizeBytes"], 0);
    assert_eq!(
        artifact["sha256"],
        protocol::sha256_hex(b""),
        "the empty byte sequence is verified"
    );
}

#[tokio::test]
async fn interrupted_publication_fences_delete_and_releases_its_private_staging_file() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let hub = start().await;
    let (_, credential, mut socket, connection) = hub.enrolled().await;
    let task = hub
        .claim_one(&mut socket, &credential, &connection, "disconnect")
        .await;
    let path = format!("/v1/worker/tasks/{task}/deliverable/artifacts/art_interrupted");
    let mut stream = tokio::net::TcpStream::connect(hub.base.trim_start_matches("http://"))
        .await
        .unwrap();
    let request = format!("PUT {path}?name=test.txt&sizeBytes={}&sha256={} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {credential}\r\n{CONNECTION_HEADER}: {connection}\r\nContent-Type: application/octet-stream\r\nExpect: 100-continue\r\nContent-Length: {}\r\n\r\n", BYTES.len(), protocol::sha256_hex(BYTES), BYTES.len());
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = [0; 12];
    tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut response))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&response, b"HTTP/1.1 100");
    stream.write_all(&BYTES[..3]).await.unwrap();
    let delete = hub
        .request_with(
            "DELETE",
            &path,
            Some(&credential),
            None,
            None,
            Some(&connection),
        )
        .await;
    assert_eq!(delete.0, 503);
    assert_eq!(download(&hub, &task, "art_interrupted", ADMIN).await.0, 404);
    drop(stream);
    let root = hub.state.as_ref().unwrap().config.home.hub_artifacts_dir();
    tokio::time::timeout(Duration::from_secs(3), async {
        while std::fs::read_dir(&root).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".myrlet-upload-")
        }) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("partial staging cleaned up");
    let retry = put_artifact(
        &hub,
        &credential,
        &connection,
        &task,
        "art_interrupted",
        &metadata("test.txt", BYTES),
    )
    .await;
    assert_eq!(retry.0, 200);
    assert_eq!(
        download(&hub, &task, "art_interrupted", ADMIN).await.1,
        BYTES
    );
}

#[tokio::test]
async fn artifact_and_link_registrations_expose_and_preserve_source_provenance() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "provenance")
        .await;
    let begin = serde_json::json!({
        "seq": 1,
        "observedAtMs": 1,
        "event": { "kind": "begin", "roundNumber": 1 },
    });
    assert_eq!(
        hub.post_worker(
            &format!("/v1/worker/tasks/{task_id}/lifecycle"),
            &credential,
            &connection,
            &begin.to_string(),
        )
        .await
        .0,
        200
    );

    let body = serde_json::json!({
        "name": "report.txt",
        "mediaType": "text/plain",
        "sizeBytes": BYTES.len(),
        "sha256": protocol::sha256_hex(BYTES),
        "sourceRoundNumber": 1,
    })
    .to_string();
    let registered =
        put_artifact(&hub, &credential, &connection, &task_id, "art_round", &body).await;
    assert_eq!(registered.0, 200, "{}", registered.1);

    let (status, receipt) = hub
        .request_with(
            "PUT",
            &format!("/v1/worker/tasks/{task_id}/deliverable/links/lnk_round"),
            Some(&credential),
            None,
            Some(
                &serde_json::json!({
                    "title": "Round one",
                    "url": "https://example.com/round",
                    "sourceRoundNumber": 1,
                })
                .to_string(),
            ),
            Some(&connection),
        )
        .await;
    assert_eq!(status, 200, "{receipt}");

    let (_, task) = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(
        task["task"]["deliverable"]["artifacts"][0]["sourceRoundNumber"],
        1
    );
    assert_eq!(
        task["task"]["deliverable"]["links"][0]["sourceRoundNumber"],
        1
    );

    // Different provenance under the same immutable ID conflicts.
    let conflict = serde_json::json!({
        "name": "report.txt",
        "mediaType": "text/plain",
        "sizeBytes": BYTES.len(),
        "sha256": protocol::sha256_hex(BYTES),
    })
    .to_string();
    let refused = put_artifact(
        &hub,
        &credential,
        &connection,
        &task_id,
        "art_round",
        &conflict,
    )
    .await;
    assert_eq!(refused.0, 409, "{}", refused.1);
    let (status, error) = hub
        .request_with(
            "PUT",
            &format!("/v1/worker/tasks/{task_id}/deliverable/links/lnk_round"),
            Some(&credential),
            None,
            Some(
                &serde_json::json!({
                    "title": "Round one",
                    "url": "https://example.com/round",
                })
                .to_string(),
            ),
            Some(&connection),
        )
        .await;
    assert_eq!(status, 409, "{error}");
    assert_eq!(error["error"], "LinkConflict");

    // A source Round that does not exist on the Task is invalid input.
    let unknown = serde_json::json!({
        "name": "report.txt",
        "mediaType": "text/plain",
        "sizeBytes": BYTES.len(),
        "sha256": protocol::sha256_hex(BYTES),
        "sourceRoundNumber": 99,
    })
    .to_string();
    let rejected = put_artifact(
        &hub,
        &credential,
        &connection,
        &task_id,
        "art_unknown_round",
        &unknown,
    )
    .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["field"], "sourceRoundNumber");
}

#[tokio::test]
async fn artifact_declarations_and_streams_over_the_size_bound_are_rejected() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "artifact-large")
        .await;

    let oversized = serde_json::json!({
        "name": "too-large.bin",
        "mediaType": "application/octet-stream",
        "sizeBytes": protocol::MAX_ARTIFACT_BYTES + 1,
        "sha256": protocol::sha256_hex(b""),
    })
    .to_string();
    let rejected = put_artifact(
        &hub,
        &credential,
        &connection,
        &task_id,
        "art_too_large",
        &oversized,
    )
    .await;
    assert_eq!(rejected.0, 413, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "ArtifactTooLarge");
    assert_eq!(
        download(&hub, &task_id, "art_too_large", ADMIN).await.0,
        404
    );

    // A stream that outruns its declared size fails verification instead of confirming.
    let streamed = put_artifact_bytes(
        &hub,
        &credential,
        &connection,
        &task_id,
        "art_stream_overflow",
        &metadata("overflow.bin", BYTES),
        &vec![0x41; BYTES.len() + 1],
    )
    .await;
    assert_eq!(streamed.0, 409, "{}", streamed.1);
    assert_eq!(streamed.1["error"], "ArtifactVerificationFailed");

    let (_, task) = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(
        task["task"]["deliverable"]["artifacts"],
        serde_json::json!([])
    );
    let root = hub.state.as_ref().unwrap().config.home.hub_artifacts_dir();
    if root.exists() {
        assert!(
            !std::fs::read_dir(&root).unwrap().any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".myrlet-upload-")
            }),
            "rejected uploads leave no staging temp under the Artifact root"
        );
    }
}

#[tokio::test]
async fn mismatched_retries_and_tampered_artifact_files_never_serve_wrong_bytes() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "artifact-verify")
        .await;

    let registered = put_artifact(
        &hub,
        &credential,
        &connection,
        &task_id,
        "art_verify",
        &metadata("report.txt", BYTES),
    )
    .await;
    assert_eq!(registered.0, 200, "{}", registered.1);

    // Reusing the confirmed ID and metadata with different bytes fails verification.
    let mut corrupted = BYTES.to_vec();
    corrupted[0] ^= 0xff;
    let retry = put_artifact_bytes(
        &hub,
        &credential,
        &connection,
        &task_id,
        "art_verify",
        &metadata("report.txt", BYTES),
        &corrupted,
    )
    .await;
    assert_eq!(retry.0, 409, "{}", retry.1);
    assert_eq!(retry.1["error"], "ArtifactVerificationFailed");
    assert_eq!(
        download(&hub, &task_id, "art_verify", ADMIN).await,
        (200, BYTES.to_vec()),
        "a rejected retry cannot replace confirmed bytes"
    );

    // Tampered or missing stored bytes keep metadata but conceal the download as 404.
    let root = hub.state.as_ref().unwrap().config.home.hub_artifacts_dir();
    let path = root.join(&task_id).join("art_verify");
    protocol::write_private_file_atomic(&path, &corrupted).unwrap();
    assert_eq!(download(&hub, &task_id, "art_verify", ADMIN).await.0, 404);
    let (_, task) = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(
        task["task"]["deliverable"]["artifacts"][0]["id"],
        "art_verify"
    );

    std::fs::remove_file(&path).unwrap();
    assert_eq!(download(&hub, &task_id, "art_verify", ADMIN).await.0, 404);
    protocol::write_private_file_atomic(&path, BYTES).unwrap();
    assert_eq!(
        download(&hub, &task_id, "art_verify", ADMIN).await,
        (200, BYTES.to_vec()),
        "the exact confirmed bytes verify again once restored"
    );
}
