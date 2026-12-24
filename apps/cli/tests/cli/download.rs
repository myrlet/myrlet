//! `download`: confirmed Artifact bytes, verification, and safe publication.

use std::path::Path;
use std::process::ExitCode;

use serde_json::Value;

use crate::support::*;

const TASK: &str = "R1DX502S605EFK24";
const ARTIFACT: &str = "art_1";

fn stub(bytes: Vec<u8>, size_bytes: u64, sha256: &str, interrupted: bool) -> ArtifactStub {
    ArtifactStub {
        id: ARTIFACT.to_string(),
        name: "report.bin".to_string(),
        media_type: Some("application/octet-stream".to_string()),
        size_bytes,
        sha256: sha256.to_string(),
        bytes,
        interrupted,
    }
}

fn entries(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(directory)
        .expect("read directory")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn download_verifies_and_writes_the_confirmed_bytes() {
    let bytes = b"binary\0payload\xff\n".to_vec();
    let sha256 = protocol::sha256_hex(&bytes);
    let hub = Hub::with_artifact(stub(bytes.clone(), bytes.len() as u64, &sha256, false));
    let url = start(hub.clone()).await;
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("report.bin");

    let (stdout, _) = ok(
        &[
            "--json",
            "download",
            TASK,
            ARTIFACT,
            "--output",
            output.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    let receipt: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(receipt["taskId"], TASK);
    assert_eq!(receipt["artifactId"], ARTIFACT);
    assert_eq!(receipt["output"], output.to_str().unwrap());
    assert_eq!(receipt["sizeBytes"], bytes.len() as u64);
    assert_eq!(receipt["sha256"], sha256);
    assert_eq!(std::fs::read(&output).unwrap(), bytes);

    // The receipt is the only stdout content; binary bytes never reach it.
    assert!(!stdout.contains("binary"), "{stdout}");
    let requests = hub.all();
    assert!(
        requests.iter().any(|request| {
            request.method == "GET"
                && request.path == "/v1/tasks/R1DX502S605EFK24/deliverable/artifacts/art_1"
                && request.authorization.as_deref() == Some("Bearer admin-token")
        }),
        "{requests:?}"
    );
}

#[tokio::test]
async fn download_prints_a_human_receipt_and_supports_zero_bytes() {
    let sha256 = protocol::sha256_hex(b"");
    let hub = Hub::with_artifact(stub(Vec::new(), 0, &sha256, false));
    let url = start(hub).await;
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("empty.bin");

    let (human, _) = ok(
        &[
            "download",
            TASK,
            ARTIFACT,
            "--output",
            output.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    assert!(human.contains("Task: R1DX502S605EFK24"), "{human}");
    assert!(human.contains("Artifact: art_1"), "{human}");
    assert!(human.contains("Bytes: 0"), "{human}");
    assert!(human.contains(&format!("Sha256: {sha256}")), "{human}");
    assert_eq!(std::fs::read(&output).unwrap(), Vec::<u8>::new());
}

#[tokio::test]
async fn download_rejects_mismatched_content_without_publishing() {
    let expected = b"expected payload";
    let served = b"tampered payload";
    assert_eq!(expected.len(), served.len());
    let hub = Hub::with_artifact(stub(
        served.to_vec(),
        served.len() as u64,
        &protocol::sha256_hex(expected),
        false,
    ));
    let url = start(hub).await;
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("report.bin");

    let (code, _, stderr) = ok_err(
        &[
            "download",
            TASK,
            ARTIFACT,
            "--output",
            output.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(stderr.contains("failed verification"), "{stderr}");
    assert!(!output.exists(), "a failed download must publish nothing");
    assert_eq!(
        entries(directory.path()),
        Vec::<String>::new(),
        "temporary file leaked"
    );
}

#[tokio::test]
async fn download_rejects_a_wrong_byte_count_without_publishing() {
    let bytes = b"short";
    let hub = Hub::with_artifact(stub(
        bytes.to_vec(),
        bytes.len() as u64 + 5,
        &protocol::sha256_hex(bytes),
        false,
    ));
    let url = start(hub).await;
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("report.bin");

    let (code, _, stderr) = ok_err(
        &[
            "download",
            TASK,
            ARTIFACT,
            "--output",
            output.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(stderr.contains("received 5 bytes, expected 10"), "{stderr}");
    assert!(!output.exists());
    assert_eq!(entries(directory.path()), Vec::<String>::new());
}

#[tokio::test]
async fn download_cleans_up_an_interrupted_response() {
    let bytes = b"interrupted payload".to_vec();
    let sha256 = protocol::sha256_hex(&bytes);
    let hub = Hub::with_artifact(stub(bytes.clone(), bytes.len() as u64, &sha256, true));
    let url = start(hub).await;
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("report.bin");

    let (code, _, stderr) = ok_err(
        &[
            "download",
            TASK,
            ARTIFACT,
            "--output",
            output.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(stderr.contains("transport failure"), "{stderr}");
    assert!(
        !output.exists(),
        "an interrupted download must publish nothing"
    );
    assert_eq!(
        entries(directory.path()),
        Vec::<String>::new(),
        "temporary file leaked"
    );
}

#[tokio::test]
async fn download_never_overwrites_an_existing_destination() {
    let bytes = b"new bytes".to_vec();
    let sha256 = protocol::sha256_hex(&bytes);
    let hub = Hub::with_artifact(stub(bytes.clone(), bytes.len() as u64, &sha256, false));
    let url = start(hub.clone()).await;
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("report.bin");
    std::fs::write(&output, b"keep me").unwrap();

    let (code, _, stderr) = ok_err(
        &[
            "download",
            TASK,
            ARTIFACT,
            "--output",
            output.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(stderr.contains("already exists"), "{stderr}");
    assert_eq!(std::fs::read(&output).unwrap(), b"keep me");
    assert_eq!(entries(directory.path()), vec!["report.bin".to_string()]);
    // The destination check happens before any Artifact bytes are requested.
    assert!(
        !hub.all()
            .iter()
            .any(|request| request.path.contains("/deliverable/artifacts/")),
        "an existing destination must fail before the download"
    );
}

#[tokio::test]
async fn download_reports_missing_and_wrong_identifiers() {
    let bytes = b"payload".to_vec();
    let sha256 = protocol::sha256_hex(&bytes);
    let hub = Hub::with_artifact(stub(bytes.clone(), bytes.len() as u64, &sha256, false));
    let url = start(hub.clone()).await;
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("report.bin");

    // A Task outside the caller's visibility reads as missing.
    hub.missing_tasks
        .lock()
        .unwrap()
        .insert("JP3NNY6X99SFGSGR".to_string());
    let (code, _, stderr) = ok_err(
        &[
            "download",
            "JP3NNY6X99SFGSGR",
            ARTIFACT,
            "--output",
            output.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(stderr.contains("no such Task"), "{stderr}");
    assert!(!output.exists());

    // A confirmed Task with an unknown Artifact ID is a runtime error.
    let (code, _, stderr) = ok_err(
        &[
            "download",
            TASK,
            "art_missing",
            "--output",
            output.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(stderr.contains("no confirmed Artifact"), "{stderr}");
    assert!(!output.exists());
}

#[tokio::test]
async fn download_reports_a_denied_task_read() {
    let bytes = b"payload".to_vec();
    let sha256 = protocol::sha256_hex(&bytes);
    let hub = Hub::with_artifact(stub(bytes.clone(), bytes.len() as u64, &sha256, false));
    hub.forbidden_tasks.lock().unwrap().insert(TASK.to_string());
    let url = start(hub).await;
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("report.bin");

    let (code, _, stderr) = ok_err(
        &[
            "download",
            TASK,
            ARTIFACT,
            "--output",
            output.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(stderr.contains("Forbidden"), "{stderr}");
    assert!(!output.exists());
}

#[tokio::test]
async fn download_requires_two_positionals_and_an_output() {
    let hub = Hub::default();
    let url = start(hub).await;

    for args in [
        vec!["download", TASK, "--output", "out.bin"],
        vec!["download", TASK, ARTIFACT],
        vec!["download", TASK, ARTIFACT, "--output", "out.bin", "--bogus"],
    ] {
        let (code, _, stderr) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {stderr}");
    }
}

fn archive_stub(bytes: &[u8]) -> ArchiveStub {
    ArchiveStub {
        bytes: bytes.to_vec(),
        etag: Some(format!("\"{}\"", protocol::sha256_hex(bytes))),
        content_length: None,
        interrupted: false,
    }
}

#[tokio::test]
async fn download_archive_verifies_and_writes_the_raw_stdout_bytes() {
    let bytes = b"{\"type\":\"unknown\"}\nnot json\n\xff".to_vec();
    let sha256 = protocol::sha256_hex(&bytes);
    let hub = Hub::with_archive(archive_stub(&bytes));
    let url = start(hub.clone()).await;
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("stdout.log");

    let (stdout, _) = ok(
        &[
            "--json",
            "download",
            TASK,
            "--archive",
            "--output",
            output.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    let receipt: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(receipt["taskId"], TASK);
    assert_eq!(receipt["archive"], true);
    assert!(receipt.get("artifactId").is_none());
    assert_eq!(receipt["output"], output.to_str().unwrap());
    assert_eq!(receipt["sizeBytes"], bytes.len() as u64);
    assert_eq!(receipt["sha256"], sha256);
    assert_eq!(std::fs::read(&output).unwrap(), bytes);
    assert!(!stdout.contains("not json"), "{stdout}");
    let requests = hub.all();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, format!("/v1/tasks/{TASK}/archive"));
    assert_eq!(
        requests[0].authorization.as_deref(),
        Some("Bearer admin-token")
    );

    let clean = Hub::with_archive(archive_stub(b"archive body\n"));
    let clean_url = start(clean).await;
    let human_output = directory.path().join("human.log");
    let (human, _) = ok(
        &[
            "download",
            TASK,
            "--archive",
            "--output",
            human_output.to_str().unwrap(),
        ],
        &clean_url,
    )
    .await;
    assert!(human.contains(&format!("Task: {TASK}")), "{human}");
    assert!(human.contains("Archive: raw stdout"), "{human}");
    assert!(human.contains("Bytes: 13"), "{human}");
}

#[tokio::test]
async fn download_archive_rejects_mismatched_content_without_publishing() {
    let served = b"tampered stdout";
    let wrong_sha256 = protocol::sha256_hex(b"expected stdout");
    let hub = Hub::with_archive(ArchiveStub {
        bytes: served.to_vec(),
        etag: Some(format!("\"{wrong_sha256}\"")),
        content_length: None,
        interrupted: false,
    });
    let url = start(hub).await;
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("stdout.log");

    let (code, _, stderr) = ok_err(
        &[
            "download",
            TASK,
            "--archive",
            "--output",
            output.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(stderr.contains("failed verification"), "{stderr}");
    assert!(!output.exists());
    assert_eq!(entries(directory.path()), Vec::<String>::new());
}

#[tokio::test]
async fn download_archive_requires_response_integrity_metadata_and_conceals_missing() {
    let directory = tempfile::tempdir().unwrap();

    let missing_etag = Hub::with_archive(ArchiveStub {
        bytes: b"stdout".to_vec(),
        etag: None,
        content_length: None,
        interrupted: false,
    });
    let missing_etag_url = start(missing_etag).await;
    let output = directory.path().join("no-etag.log");
    let (code, _, stderr) = ok_err(
        &[
            "download",
            TASK,
            "--archive",
            "--output",
            output.to_str().unwrap(),
        ],
        &missing_etag_url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(stderr.contains("SHA-256 ETag"), "{stderr}");
    assert!(!output.exists());
    assert_eq!(entries(directory.path()), Vec::<String>::new());

    let interrupted_bytes = b"interrupted archive";
    let mut interrupted = archive_stub(interrupted_bytes);
    interrupted.interrupted = true;
    interrupted.content_length = Some(interrupted_bytes.len() as u64 + 5);
    let interrupted = Hub::with_archive(interrupted);
    let interrupted_url = start(interrupted).await;
    let output = directory.path().join("interrupted.log");
    let (code, _, stderr) = ok_err(
        &[
            "download",
            TASK,
            "--archive",
            "--output",
            output.to_str().unwrap(),
        ],
        &interrupted_url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(!output.exists());
    assert_eq!(entries(directory.path()), Vec::<String>::new());

    let empty = Hub::default();
    let empty_url = start(empty).await;
    let output = directory.path().join("missing.log");
    let (code, _, stderr) = ok_err(
        &[
            "download",
            TASK,
            "--archive",
            "--output",
            output.to_str().unwrap(),
        ],
        &empty_url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(stderr.contains("NotFound"), "{stderr}");
    assert!(!output.exists());
}

#[tokio::test]
async fn download_archive_never_overwrites_an_existing_destination() {
    let hub = Hub::with_archive(archive_stub(b"new stdout"));
    let url = start(hub.clone()).await;
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("stdout.log");
    std::fs::write(&output, b"keep me").unwrap();

    let (code, _, stderr) = ok_err(
        &[
            "download",
            TASK,
            "--archive",
            "--output",
            output.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(stderr.contains("already exists"), "{stderr}");
    assert_eq!(std::fs::read(&output).unwrap(), b"keep me");
    assert_eq!(entries(directory.path()), vec!["stdout.log".to_string()]);
    assert!(
        hub.all().is_empty(),
        "an existing destination must fail before the archive request"
    );
}

#[tokio::test]
async fn download_archive_conflicts_with_artifact_id_and_requires_output() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    for args in [
        vec![
            "download",
            TASK,
            ARTIFACT,
            "--archive",
            "--output",
            "out.bin",
        ],
        vec!["download", TASK, "--archive"],
        vec![
            "download",
            TASK,
            "--archive",
            "--output",
            "out.bin",
            "--bogus",
        ],
    ] {
        let (code, _, stderr) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {stderr}");
    }
    assert!(hub.all().is_empty());
}
