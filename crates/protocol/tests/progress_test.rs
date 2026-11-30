//! Progress contract coverage: file validation, normalization, stable digest bytes,
//! summary derivation, flat wire envelope, and the local `progress sync` command.

use myrlet_protocol::progress::{
    ProgressFileDocument, ProgressReportRequest, ProgressSummary, ProgressValidationError,
    StepStatus, MAX_PROGRESS_FILE_BYTES, MAX_PROGRESS_REPORT_BYTES,
};
use myrlet_protocol::{LocalCommand, ProgressStep};
use sha2::{Digest, Sha256};

fn sample() -> &'static str {
    r#"{
      "progress": [
        {"index": 1, "title": "Build Worker", "status": "done", "startedAtMs": 1000, "endedAtMs": 4000},
        {"index": 2, "title": "Run tests", "status": "running", "detail": "Checking reconnect", "startedAtMs": 4000, "estimatedEndAtMs": 12000},
        {"index": 3, "title": "Review results", "status": "pending"}
      ],
      "estimatedRemainingMs": 15000
    }"#
}

fn digest(document: &ProgressFileDocument) -> [u8; 32] {
    Sha256::digest(document.canonical_bytes().expect("canonical")).into()
}

fn document_with_detail(detail: &str, estimate: Option<u64>) -> ProgressFileDocument {
    ProgressFileDocument {
        progress: vec![ProgressStep {
            index: 1,
            title: "t".into(),
            status: StepStatus::Pending,
            detail: Some(detail.into()),
            started_at_ms: None,
            ended_at_ms: None,
            estimated_end_at_ms: None,
        }],
        estimated_remaining_ms: estimate,
    }
}

#[test]
fn parses_the_documented_example_and_orders_steps_by_index() {
    let document = ProgressFileDocument::parse_bounded(sample().as_bytes()).expect("valid");
    assert_eq!(
        document
            .progress
            .iter()
            .map(|s| s.index)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(document.progress[0].status, StepStatus::Done);
    assert_eq!(
        document.progress[1].detail.as_deref(),
        Some("Checking reconnect")
    );
    assert_eq!(document.estimated_remaining_ms, Some(15_000));
}

#[test]
fn out_of_order_input_normalizes_to_the_same_digest() {
    let shuffled = r#"{
      "estimatedRemainingMs": 15000,
      "progress": [
        {"status": "pending", "title": "Review results", "index": 3},
        {"title": "Run tests", "index": 2, "status": "running", "detail": "Checking reconnect", "startedAtMs": 4000, "estimatedEndAtMs": 12000},
        {"index": 1, "title": "Build Worker", "status": "done", "endedAtMs": 4000, "startedAtMs": 1000}
      ]
    }"#;
    let ordered = ProgressFileDocument::parse_bounded(sample().as_bytes()).unwrap();
    let reordered = ProgressFileDocument::parse_bounded(shuffled.as_bytes()).unwrap();
    assert_eq!(ordered, reordered);
    assert_eq!(digest(&ordered), digest(&reordered));
    // Step member order is canonical too: the serialized step starts with index/name/status.
    let steps = String::from_utf8(ordered.canonical_bytes().unwrap()).unwrap();
    assert!(steps.starts_with(r#"{"progress":[{"index":1,"title":"Build Worker","status":"done""#));
}

#[test]
fn unknown_fields_and_formatting_do_not_change_the_digest() {
    let noisy = r#"{
      "extra": {"nested": true},
      "progress": [
        {"index": 1, "title": "Build Worker", "status": "done", "startedAtMs": 1000, "endedAtMs": 4000, "color": "red"},
        {"index": 2, "title": "Run tests", "status": "running", "detail": "Checking reconnect", "startedAtMs": 4000, "estimatedEndAtMs": 12000},
        {"index": 3, "title": "Review results", "status": "pending", "unknown": null}
      ],
      "estimatedRemainingMs": 15000,
      "later": 1
    }"#;
    let clean = ProgressFileDocument::parse_bounded(sample().as_bytes()).unwrap();
    let noisy = ProgressFileDocument::parse_bounded(noisy.as_bytes()).unwrap();
    assert_eq!(digest(&clean), digest(&noisy));
}

#[test]
fn rejects_malformed_documents_without_accepting_any_step() {
    let cases = [
        (
            r#"{"progress":[{"index":0,"title":"t","status":"pending"}]}"#,
            "zero index",
        ),
        (
            r#"{"progress":[{"index":1,"title":"t","status":"pending"},{"index":1,"title":"u","status":"pending"}]}"#,
            "duplicate index",
        ),
        (
            r#"{"progress":[{"index":1,"title":"  ","status":"pending"}]}"#,
            "blank title",
        ),
        (
            r#"{"progress":[{"index":1,"title":"t","status":"pending","startedAtMs":9,"endedAtMs":8}]}"#,
            "end before start",
        ),
        (
            r#"{"progress":[{"index":1,"title":"t","status":"working"}]}"#,
            "bad status",
        ),
        (
            r#"{"progress":[{"index":1,"title":"t","status":"pending","startedAtMs":-1}]}"#,
            "negative time",
        ),
        (
            r#"{"progress":[{"index":-1,"title":"t","status":"pending"}]}"#,
            "negative index",
        ),
    ];
    for (raw, label) in cases {
        assert!(
            ProgressFileDocument::parse_bounded(raw.as_bytes()).is_err(),
            "{label} must be rejected"
        );
    }
    let empty = ProgressFileDocument::parse_bounded(br#"{"progress":[]}"#).unwrap();
    assert!(empty.progress.is_empty());
}

#[test]
fn rejects_missing_or_non_array_progress_and_invalid_json() {
    assert!(matches!(
        ProgressFileDocument::parse_bounded(br#"{"estimatedRemainingMs":5}"#),
        Err(ProgressValidationError::InvalidJson(_))
    ));
    assert!(matches!(
        ProgressFileDocument::parse_bounded(br#"{"progress":null}"#),
        Err(ProgressValidationError::InvalidJson(_))
    ));
    assert!(matches!(
        ProgressFileDocument::parse_bounded(b"not json"),
        Err(ProgressValidationError::InvalidJson(_))
    ));
}

#[test]
fn enforces_the_raw_file_and_normalized_report_bounds() {
    let oversized = vec![b' '; MAX_PROGRESS_FILE_BYTES + 1];
    assert!(matches!(
        ProgressFileDocument::parse_bounded(&oversized),
        Err(ProgressValidationError::FileTooLarge)
    ));

    // Whitespace padding inside the 64 KiB file budget normalizes away; detail text does not.
    let padding = format!(
        r#"{{"progress":[],"pad":"{}"}}"#,
        "x".repeat(MAX_PROGRESS_FILE_BYTES / 2)
    );
    assert!(padding.len() < MAX_PROGRESS_FILE_BYTES);
    assert!(ProgressFileDocument::parse_bounded(padding.as_bytes()).is_ok());

    let mut steps = Vec::new();
    let mut index = 1;
    while serde_json::to_vec(&ProgressFileDocument {
        progress: steps.clone(),
        estimated_remaining_ms: None,
    })
    .unwrap()
    .len()
        <= MAX_PROGRESS_REPORT_BYTES
    {
        steps.push(ProgressStep {
            index,
            title: "t".into(),
            status: StepStatus::Pending,
            detail: Some("d".repeat(200)),
            started_at_ms: None,
            ended_at_ms: None,
            estimated_end_at_ms: None,
        });
        index += 1;
    }
    let raw = serde_json::to_vec(&ProgressFileDocument {
        progress: steps,
        estimated_remaining_ms: None,
    })
    .unwrap();
    assert!(raw.len() > MAX_PROGRESS_REPORT_BYTES);
    // The file itself may sit under 64 KiB yet normalize above the compact report bound.
    assert!(raw.len() <= MAX_PROGRESS_FILE_BYTES);
    assert!(matches!(
        ProgressFileDocument::parse_bounded(&raw),
        Err(ProgressValidationError::ReportTooLarge)
    ));
}

#[test]
fn summary_counts_done_and_skipped_and_floors_percentage() {
    let document = ProgressFileDocument::parse_bounded(sample().as_bytes()).unwrap();
    assert_eq!(
        document.summary(),
        ProgressSummary {
            resolved_steps: 1,
            total_steps: 3,
            percentage: Some(33),
            estimated_remaining_ms: Some(15_000),
        }
    );

    let two = ProgressFileDocument::parse_bounded(
        br#"{"progress":[{"index":1,"title":"a","status":"done"},{"index":2,"title":"b","status":"skipped"}]}"#,
    )
    .unwrap();
    assert_eq!(two.summary().percentage, Some(100));
    assert_eq!(two.summary().resolved_steps, 2);

    let empty = ProgressFileDocument::parse_bounded(br#"{"progress":[]}"#).unwrap();
    assert_eq!(
        empty.summary(),
        ProgressSummary {
            resolved_steps: 0,
            total_steps: 0,
            percentage: None,
            estimated_remaining_ms: None,
        }
    );
}

#[test]
fn summary_keeps_zero_and_null_estimates_distinct() {
    let zero = ProgressFileDocument::parse_bounded(
        br#"{"progress":[{"index":1,"title":"a","status":"running"}],"estimatedRemainingMs":0}"#,
    )
    .unwrap();
    assert_eq!(zero.summary().estimated_remaining_ms, Some(0));
    assert_eq!(
        serde_json::to_value(zero.summary()).unwrap()["estimatedRemainingMs"],
        serde_json::json!(0)
    );

    let unknown = ProgressFileDocument::parse_bounded(
        br#"{"progress":[{"index":1,"title":"a","status":"running"}],"estimatedRemainingMs":null}"#,
    )
    .unwrap();
    assert_eq!(unknown.summary().estimated_remaining_ms, None);
    assert_eq!(
        serde_json::to_value(unknown.summary()).unwrap()["estimatedRemainingMs"],
        serde_json::Value::Null
    );
}

#[test]
fn report_request_is_flat_on_the_wire() {
    let request: ProgressReportRequest = serde_json::from_str(
        r#"{"observedAtMs":1764070000123,"progress":[{"index":1,"title":"Run tests","status":"running"}],"estimatedRemainingMs":20000}"#,
    )
    .expect("flat envelope");
    assert_eq!(request.observed_at_ms, 1_764_070_000_123);
    assert_eq!(request.report.progress.len(), 1);
    assert_eq!(request.report.estimated_remaining_ms, Some(20_000));
    assert!(request.validate().is_ok());
    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        serde_json::json!({
            "observedAtMs": 1764070000123_i64,
            "progress": [{"index": 1, "title": "Run tests", "status": "running"}],
            "estimatedRemainingMs": 20000
        })
    );
    // An explicitly empty plan is valid on the wire too.
    let empty: ProgressReportRequest =
        serde_json::from_str(r#"{"observedAtMs":1,"progress":[]}"#).unwrap();
    assert!(empty.validate().is_ok());
    assert!(empty.report.estimated_remaining_ms.is_none());
}

#[test]
fn report_envelope_rejects_unknown_top_level_fields() {
    // The HTTP envelope stays wire-shape strict. Unknown members are tolerated only in the
    // Harness-owned file, never beside `observedAtMs`/`progress` on the wire.
    let cases = [
        (
            r#"{"observedAtMs":1,"progress":[],"epoch":7}"#,
            "old epoch field",
        ),
        (
            r#"{"epoch":7,"observedAtMs":1,"progress":[]}"#,
            "leading epoch field",
        ),
        (
            r#"{"observedAtMs":1,"progress":[],"text":"legacy"}"#,
            "old text field",
        ),
        (
            r#"{"observedAtMs":1,"text":"legacy"}"#,
            "text instead of progress",
        ),
        (
            r#"{"observedAtMs":1,"progress":[],"deliveryId":"d"}"#,
            "delivery id",
        ),
        (
            r#"{"observedAtMs":1,"progress":[],"detail":"t"}"#,
            "step field hoisted onto the envelope",
        ),
    ];
    for (raw, label) in cases {
        assert!(
            serde_json::from_str::<ProgressReportRequest>(raw).is_err(),
            "{label} must be rejected on the HTTP envelope"
        );
    }
}

#[test]
fn report_envelope_accepts_a_valid_flat_request_with_and_without_eta() {
    let with_eta: ProgressReportRequest = serde_json::from_str(
        r#"{"observedAtMs":5,"progress":[{"index":1,"title":"Run tests","status":"running"}],"estimatedRemainingMs":20000}"#,
    )
    .expect("flat request with ETA");
    assert_eq!(with_eta.observed_at_ms, 5);
    assert_eq!(with_eta.report.progress.len(), 1);
    assert_eq!(with_eta.report.estimated_remaining_ms, Some(20_000));
    assert!(with_eta.validate().is_ok());

    let without_eta: ProgressReportRequest = serde_json::from_str(
        r#"{"observedAtMs":5,"progress":[{"index":1,"title":"Run tests","status":"running"}]}"#,
    )
    .expect("flat request without ETA");
    assert_eq!(without_eta.observed_at_ms, 5);
    assert!(without_eta.report.estimated_remaining_ms.is_none());
    assert!(without_eta.validate().is_ok());

    // The Hub does not repeat full step validation: an envelope carrying an otherwise
    // invalid step (here: a duplicate index) still deserializes, and `validate` only
    // bounds the normalized known report.
    let duplicated: ProgressReportRequest = serde_json::from_str(
        r#"{"observedAtMs":5,"progress":[{"index":1,"title":"a","status":"pending"},{"index":1,"title":"b","status":"done"}]}"#,
    )
    .expect("Hub envelope check does not run step validation");
    assert!(duplicated.validate().is_ok());

    // Unknown members *inside* a step belong to the Harness-owned file and stay
    // tolerated; only the envelope itself is closed. Serialization drops them.
    let noisy_step: ProgressReportRequest = serde_json::from_str(
        r#"{"observedAtMs":5,"progress":[{"index":1,"title":"t","status":"running","color":"red"}]}"#,
    )
    .expect("unknown step members stay tolerated at the file boundary");
    assert_eq!(noisy_step.report.progress[0].title, "t");
    assert_eq!(
        serde_json::to_value(&noisy_step).unwrap(),
        serde_json::json!({
            "observedAtMs": 5,
            "progress": [{"index": 1, "title": "t", "status": "running"}]
        }),
        "round-trip emits the flat, normalized shape without the unknown member"
    );
}

#[test]
fn report_validation_bounds_only_the_normalized_known_fields() {
    let mut request = ProgressReportRequest {
        observed_at_ms: 1,
        report: ProgressFileDocument::default(),
    };
    request.report.progress.push(ProgressStep {
        index: 1,
        title: "t".into(),
        status: StepStatus::Pending,
        detail: Some("d".repeat(MAX_PROGRESS_REPORT_BYTES + 1)),
        started_at_ms: None,
        ended_at_ms: None,
        estimated_end_at_ms: None,
    });
    assert!(matches!(
        request.validate(),
        Err(ProgressValidationError::ReportTooLarge)
    ));
}

#[test]
fn normalized_limit_counts_a_nullable_task_estimate() {
    // The bound is the compact encoding of the known fields, and the docs list the
    // nullable Task estimate among them. A report sized to just under the limit without
    // the estimate must fail once the estimate is added.
    let empty_len = document_with_detail("", None)
        .canonical_bytes()
        .unwrap()
        .len();

    // A detail that fills the report to exactly the limit without the estimate.
    let detail_without_eta = "d".repeat(MAX_PROGRESS_REPORT_BYTES - empty_len);
    let without_eta = document_with_detail(&detail_without_eta, None);
    assert_eq!(
        without_eta.canonical_bytes().unwrap().len(),
        MAX_PROGRESS_REPORT_BYTES
    );
    let request_without_eta = ProgressReportRequest {
        observed_at_ms: 1,
        report: without_eta,
    };
    assert!(request_without_eta.validate().is_ok());

    // Adding the nullable estimate grows the normalized bytes past the limit, so the Hub
    // bound alone rejects it: the estimate is part of the counted report.
    let with_eta = ProgressReportRequest {
        observed_at_ms: 1,
        report: document_with_detail(&detail_without_eta, Some(u64::MAX)),
    };
    assert!(
        with_eta.report.canonical_bytes().unwrap().len() > MAX_PROGRESS_REPORT_BYTES,
        "the nullable estimate must be counted in the normalized bound"
    );
    assert!(matches!(
        with_eta.validate(),
        Err(ProgressValidationError::ReportTooLarge)
    ));
}

#[test]
fn local_progress_sync_command_is_task_scoped_and_snake_case() {
    let command = myrlet_protocol::local::parse_request(
        r#"{"operation":"progress_sync","taskId":"task_01"}"#,
    )
    .expect("progress sync request");
    assert_eq!(command.task_id(), "task_01");
    assert_eq!(command.kind(), "progress.sync");
    assert_eq!(
        serde_json::to_value(LocalCommand::ProgressSync {
            task_id: "task_01".into()
        })
        .unwrap(),
        serde_json::json!({ "operation": "progress_sync", "taskId": "task_01" })
    );
}
