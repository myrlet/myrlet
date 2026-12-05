//! Deliverable Artifact upload/download and Link writes over the Hub HTTP surface.

use base64::Engine;
use reqwest::Client;

use crate::common::*;

const BYTES: &[u8] = b"artifact bytes for the authorized download\n";

fn metadata(name: &str, bytes: &[u8]) -> String {
    serde_json::json!({
        "name": name,
        "mediaType": "text/plain",
        "sizeBytes": bytes.len(),
        "sha256": myrlet_protocol::sha256_hex(bytes),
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
    hub.request_with(
        "PUT",
        &format!("/v1/worker/tasks/{task_id}/deliverable/artifacts/{artifact_id}"),
        Some(credential),
        None,
        Some(body),
        Some(connection),
    )
    .await
}

async fn post_chunk(
    hub: &Hub,
    credential: &str,
    connection: &str,
    task_id: &str,
    artifact_id: &str,
    offset: u64,
    bytes: &[u8],
) -> (u16, serde_json::Value) {
    let body = serde_json::json!({
        "offset": offset,
        "dataBase64": base64::engine::general_purpose::STANDARD.encode(bytes),
    })
    .to_string();
    hub.post_worker(
        &format!("/v1/worker/tasks/{task_id}/deliverable/artifacts/{artifact_id}/chunks"),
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
    artifact_id: &str,
) -> (u16, serde_json::Value) {
    hub.post_worker(
        &format!("/v1/worker/tasks/{task_id}/deliverable/artifacts/{artifact_id}/finalize"),
        credential,
        connection,
        "{}",
    )
    .await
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
    assert_eq!(registered.1["receivedBytes"], 0);
    assert_eq!(registered.1["confirmed"], false);

    // An unconfirmed Artifact is neither in Task detail nor downloadable.
    let (status, body) = download(&hub, &task_id, "art_download", ADMIN).await;
    assert_eq!(status, 404, "unconfirmed is concealed: {body:?}");
    let (_, task) = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(
        task["task"]["deliverable"]["artifacts"],
        serde_json::json!([])
    );

    let split = BYTES.len() / 2;
    let first = post_chunk(
        &hub,
        &credential,
        &connection,
        &task_id,
        "art_download",
        0,
        &BYTES[..split],
    )
    .await;
    assert_eq!(first.0, 200, "{}", first.1);
    assert_eq!(first.1["receivedBytes"], split);
    let repeated = post_chunk(
        &hub,
        &credential,
        &connection,
        &task_id,
        "art_download",
        0,
        &BYTES[..split],
    )
    .await;
    assert_eq!(repeated.1["receivedBytes"], split);
    let rest = post_chunk(
        &hub,
        &credential,
        &connection,
        &task_id,
        "art_download",
        split as u64,
        &BYTES[split..],
    )
    .await;
    assert_eq!(rest.0, 200, "{}", rest.1);

    let confirmed = finalize(&hub, &credential, &connection, &task_id, "art_download").await;
    assert_eq!(confirmed.0, 200, "{}", confirmed.1);
    assert_eq!(confirmed.1["confirmed"], true);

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
            "sha256": myrlet_protocol::sha256_hex(b"x"),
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
async fn zero_byte_artifact_finalizes_and_downloads_empty_bytes() {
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
    assert_eq!(registered.1["receivedBytes"], 0);
    assert_eq!(registered.1["confirmed"], false);

    // The Worker sends no chunk for an empty file; finalization must still verify it.
    let confirmed = finalize(&hub, &credential, &connection, &task_id, "art_empty").await;
    assert_eq!(confirmed.0, 200, "{}", confirmed.1);
    assert_eq!(confirmed.1["confirmed"], true);
    assert_eq!(confirmed.1["receivedBytes"], 0);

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
        myrlet_protocol::sha256_hex(b""),
        "the empty byte sequence is verified"
    );
}
