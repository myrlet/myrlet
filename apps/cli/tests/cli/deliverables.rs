//! Direct pull-mode Artifact attach: staging cleanup and streamed uploads.

use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{Path as AxumPath, Query};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::put;
use axum::{Json, Router};
use futures::StreamExt;
use protocol::{ArtifactRegistrationRequest, ArtifactUploadReceipt, ExecutorKind, SlotId, TaskId};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::support::*;

const TASK_ID: &str = "R1DX502S605EFK24";

fn local_home(url: &str) -> tempfile::TempDir {
    let home = short_worker_home("worker-bearer", url);
    let tasks_dir = home.path().join("worker/tasks");
    let store = execution::TaskStore::open(tasks_dir.clone()).unwrap();
    let task_dir = tasks_dir.join(TASK_ID);
    protocol::ensure_private_dir(&task_dir).unwrap();
    let record = execution::LocalTaskRecord::new(
        TaskId::new(TASK_ID).unwrap(),
        SlotId::new("slot-1"),
        ExecutorKind::Claude,
        task_dir,
    );
    assert!(store.register_if_absent(record).unwrap());
    home
}

async fn start_stub(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}

fn assert_no_staged_artifacts(home: &Path) {
    let artifacts = home.join("worker/tasks").join(TASK_ID).join("artifacts");
    match std::fs::read_dir(&artifacts) {
        Ok(entries) => {
            let names: Vec<_> = entries
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            assert!(names.is_empty(), "staged files remain: {names:?}");
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => panic!("could not inspect staged Artifacts: {error}"),
    }
}

#[tokio::test]
async fn direct_attach_cleans_stage_after_rejected_upload() {
    let app = Router::new().route(
        "/v1/worker/tasks/:task_id/deliverable/artifacts/:artifact_id",
        put(|body: Body| async move {
            let _ = axum::body::to_bytes(body, usize::MAX).await;
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "ArtifactConflict",
                    "message": "stub rejected the upload",
                })),
            )
                .into_response()
        }),
    );
    let url = start_stub(app).await;
    let home = local_home(&url);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("report.bin");
    std::fs::write(&source, vec![0x5a; 4096]).unwrap();

    let (code, _stdout, stderr) = run_with_home(
        &["attach", TASK_ID, source.to_str().unwrap()],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(stderr.contains("ArtifactConflict"), "{stderr}");
    assert_no_staged_artifacts(home.path());
}

struct UploadObservation {
    bytes: u64,
    chunks: usize,
    content_length: Option<String>,
    transfer_encoding: Option<String>,
    digest: String,
    metadata_size: u64,
    metadata_sha256: String,
}

#[tokio::test]
async fn direct_attach_streams_the_staged_file() {
    let observed = Arc::new(Mutex::new(None::<UploadObservation>));
    let handler_observed = Arc::clone(&observed);
    let app = Router::new().route(
        "/v1/worker/tasks/:task_id/deliverable/artifacts/:artifact_id",
        put(
            move |AxumPath((task_id, artifact_id)): AxumPath<(String, String)>,
                  headers: HeaderMap,
                  Query(metadata): Query<ArtifactRegistrationRequest>,
                  body: Body| {
                let observed = Arc::clone(&handler_observed);
                async move {
                    let content_length = headers
                        .get(header::CONTENT_LENGTH)
                        .and_then(|value| value.to_str().ok())
                        .map(str::to_owned);
                    let transfer_encoding = headers
                        .get(header::TRANSFER_ENCODING)
                        .and_then(|value| value.to_str().ok())
                        .map(str::to_owned);
                    let mut hasher = Sha256::new();
                    let mut bytes = 0u64;
                    let mut chunks = 0usize;
                    let mut stream = body.into_data_stream();
                    while let Some(chunk) = stream.next().await {
                        let chunk = chunk.expect("request body chunk");
                        hasher.update(&chunk);
                        bytes += chunk.len() as u64;
                        chunks += 1;
                    }
                    let digest = protocol::hex_lower(hasher.finalize());
                    *observed.lock().unwrap() = Some(UploadObservation {
                        bytes,
                        chunks,
                        content_length,
                        transfer_encoding,
                        digest: digest.clone(),
                        metadata_size: metadata.size_bytes,
                        metadata_sha256: metadata.sha256.clone(),
                    });
                    if bytes != metadata.size_bytes || digest != metadata.sha256 {
                        return Response::builder()
                            .status(StatusCode::CONFLICT)
                            .header(header::CONTENT_TYPE, "application/json")
                            .body(Body::from(
                                json!({
                                    "error": "ArtifactVerificationFailed",
                                    "message": "stub body verification failed",
                                })
                                .to_string(),
                            ))
                            .unwrap();
                    }
                    Json(ArtifactUploadReceipt {
                        task_id: TaskId::new(task_id).unwrap(),
                        artifact_id,
                        confirmed: true,
                    })
                    .into_response()
                }
            },
        ),
    );
    let url = start_stub(app).await;
    let home = local_home(&url);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("report.bin");
    let payload: Vec<u8> = (0..256 * 1024).map(|index| (index % 251) as u8).collect();
    std::fs::write(&source, &payload).unwrap();

    let (code, stdout, stderr) = run_with_home(
        &["--json", "attach", TASK_ID, source.to_str().unwrap()],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{stderr}");
    let reply: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(reply["operation"], "attach");
    assert_eq!(reply["hubConfirmed"], true);
    assert!(
        reply["artifactId"]
            .as_str()
            .is_some_and(|id| id.starts_with("art_")),
        "{reply}"
    );

    let observation = observed
        .lock()
        .unwrap()
        .take()
        .expect("artifact upload reached the Hub");
    assert_eq!(observation.bytes, payload.len() as u64);
    assert_eq!(observation.metadata_size, payload.len() as u64);
    assert_eq!(observation.digest, observation.metadata_sha256);
    assert!(
        observation.content_length.is_none(),
        "a streamed upload must not announce Content-Length"
    );
    assert!(
        observation
            .transfer_encoding
            .as_deref()
            .is_some_and(|value| value.to_ascii_lowercase().contains("chunked")),
        "expected chunked encoding, got {:?}",
        observation.transfer_encoding
    );
    assert!(
        observation.chunks > 1,
        "expected multiple streamed body chunks, got {}",
        observation.chunks
    );
    assert_no_staged_artifacts(home.path());
}
