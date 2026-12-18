//! Progress contract coverage: file validation, normalization, stable digest bytes,
//! summary derivation, flat wire envelope, step estimates, and the local `progress`
//! command.

use protocol::{LocalCommand, ProgressStep, TaskId};
use protocol::{
    ProgressFileDocument, ProgressReportRequest, ProgressSummary, ProgressValidationError,
    StepStatus, MAX_PROGRESS_FILE_BYTES, MAX_PROGRESS_REPORT_BYTES, MAX_RESULT_BYTES,
};

fn report(observed_at_ms: i64, round_number: u32) -> ProgressReportRequest {
    ProgressReportRequest {
        observed_at_ms,
        round_number,
        report: ProgressFileDocument::default(),
    }
}
use sha2::{Digest, Sha256};

fn sample() -> &'static str {
    r#"{
      "progress": [
        {"index": 1, "title": "Build Worker", "status": "done", "estimateMin": 10, "startedAtMs": 1000},
        {"index": 2, "title": "Run tests", "status": "running", "detail": "Checking reconnect", "estimateMin": 5, "startedAtMs": 4000},
        {"index": 3, "title": "Review results", "status": "pending", "estimateMin": 2}
      ]
    }"#
}

fn digest(document: &ProgressFileDocument) -> [u8; 32] {
    Sha256::digest(document.canonical_bytes().expect("canonical")).into()
}

fn document_with_detail(detail: &str) -> ProgressFileDocument {
    ProgressFileDocument {
        progress: vec![ProgressStep {
            index: 1,
            title: "t".into(),
            status: StepStatus::Pending,
            detail: Some(detail.into()),
            estimate_min: 1,
            started_at_ms: None,
            ended_at_ms: None,
        }],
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
    assert_eq!(document.progress[0].estimate_min, 10);
    assert_eq!(
        document.progress[1].detail.as_deref(),
        Some("Checking reconnect")
    );
    assert_eq!(document.progress[2].estimate_min, 2);
}

#[test]
fn out_of_order_input_normalizes_to_the_same_digest() {
    let shuffled = r#"{
      "progress": [
        {"status": "pending", "title": "Review results", "index": 3, "estimateMin": 2},
        {"title": "Run tests", "index": 2, "status": "running", "detail": "Checking reconnect", "startedAtMs": 4000, "estimateMin": 5},
        {"index": 1, "title": "Build Worker", "status": "done", "startedAtMs": 1000, "estimateMin": 10}
      ]
    }"#;
    let ordered = ProgressFileDocument::parse_bounded(sample().as_bytes()).unwrap();
    let reordered = ProgressFileDocument::parse_bounded(shuffled.as_bytes()).unwrap();
    assert_eq!(ordered, reordered);
    assert_eq!(digest(&ordered), digest(&reordered));
    // Step member order is canonical too: the serialized step starts with index/title/status.
    let steps = String::from_utf8(ordered.canonical_bytes().unwrap()).unwrap();
    assert!(steps.starts_with(
        r#"{"progress":[{"index":1,"title":"Build Worker","status":"done","estimateMin":10"#
    ));
}

#[test]
fn unknown_fields_formatting_and_old_whole_task_estimates_do_not_change_the_digest() {
    let noisy = r#"{
      "extra": {"nested": true},
      "progress": [
        {"index": 1, "title": "Build Worker", "status": "done", "estimateMin": 10, "startedAtMs": 1000, "color": "red"},
        {"index": 2, "title": "Run tests", "status": "running", "detail": "Checking reconnect", "estimateMin": 5, "startedAtMs": 4000},
        {"index": 3, "title": "Review results", "status": "pending", "estimateMin": 2, "unknown": null}
      ],
      "estimatedRemainingMs": 15000,
      "later": 1
    }"#;
    let clean = ProgressFileDocument::parse_bounded(sample().as_bytes()).unwrap();
    let noisy = ProgressFileDocument::parse_bounded(noisy.as_bytes()).unwrap();
    assert_eq!(digest(&clean), digest(&noisy));
    assert!(
        !String::from_utf8(clean.canonical_bytes().unwrap())
            .unwrap()
            .contains("estimatedRemainingMs"),
        "the removed whole-Task estimate is not carried through"
    );
}

#[test]
fn a_harness_supplied_actual_end_is_validated_and_preserved() {
    let document = ProgressFileDocument::parse_bounded(
        br#"{"progress":[{"index":1,"title":"t","status":"done","estimateMin":1,"startedAtMs":9,"endedAtMs":12}]}"#,
    )
    .unwrap();
    assert_eq!(document.progress[0].started_at_ms, Some(9));
    assert_eq!(document.progress[0].ended_at_ms, Some(12));
}

#[test]
fn rejects_malformed_documents_without_accepting_any_step() {
    let cases = [
        (
            r#"{"progress":[{"index":0,"title":"t","status":"pending","estimateMin":1}]}"#,
            "zero index",
        ),
        (
            r#"{"progress":[{"index":1,"title":"t","status":"pending","estimateMin":1},{"index":1,"title":"u","status":"pending","estimateMin":1}]}"#,
            "duplicate index",
        ),
        (
            r#"{"progress":[{"index":1,"title":"  ","status":"pending","estimateMin":1}]}"#,
            "blank title",
        ),
        (
            r#"{"progress":[{"index":1,"title":"t","status":"pending","estimateMin":1,"startedAtMs":9,"endedAtMs":8}]}"#,
            "end before start",
        ),
        (
            r#"{"progress":[{"index":1,"title":"t","status":"working","estimateMin":1}]}"#,
            "bad status",
        ),
        (
            r#"{"progress":[{"index":1,"title":"t","status":"pending","estimateMin":1,"startedAtMs":-1}]}"#,
            "negative time",
        ),
        (
            r#"{"progress":[{"index":-1,"title":"t","status":"pending","estimateMin":1}]}"#,
            "negative index",
        ),
        (
            r#"{"progress":[{"index":1,"title":"t","status":"pending"}]}"#,
            "omitted estimateMin",
        ),
        (
            r#"{"progress":[{"index":1,"title":"t","status":"pending","estimateMin":null}]}"#,
            "null estimateMin",
        ),
        (
            r#"{"progress":[{"index":1,"title":"t","status":"pending","estimateMin":0}]}"#,
            "zero estimateMin",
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
fn zero_estimate_has_its_own_validation_error() {
    assert!(matches!(
        ProgressFileDocument::parse_bounded(
            br#"{"progress":[{"index":1,"title":"t","status":"pending","estimateMin":0}]}"#
        ),
        Err(ProgressValidationError::InvalidEstimate(1))
    ));
}

#[test]
fn a_pending_only_plan_with_required_estimates_is_valid() {
    let document = ProgressFileDocument::parse_bounded(
        br#"{"progress":[{"index":1,"title":"Plan","status":"pending","estimateMin":1},{"index":2,"title":"Review","status":"pending","estimateMin":30}]}"#,
    )
    .unwrap();
    assert_eq!(document.summary().resolved_steps, 0);
    assert_eq!(document.progress[0].estimate_min, 1);
    assert_eq!(document.progress[1].estimate_min, 30);
}

#[test]
fn a_later_report_may_revise_a_step_estimate() {
    let first = ProgressFileDocument::parse_bounded(
        br#"{"progress":[{"index":1,"title":"Build","status":"running","estimateMin":10}]}"#,
    )
    .unwrap();
    let revised = ProgressFileDocument::parse_bounded(
        br#"{"progress":[{"index":1,"title":"Build","status":"running","estimateMin":3}]}"#,
    )
    .unwrap();
    assert_eq!(first.progress[0].estimate_min, 10);
    assert_eq!(revised.progress[0].estimate_min, 3);
    assert_ne!(digest(&first), digest(&revised));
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
            estimate_min: 1,
            started_at_ms: None,
            ended_at_ms: None,
        });
        index += 1;
    }
    let raw = serde_json::to_vec(&ProgressFileDocument { progress: steps }).unwrap();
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
        }
    );

    let two = ProgressFileDocument::parse_bounded(
        br#"{"progress":[{"index":1,"title":"a","status":"done","estimateMin":1},{"index":2,"title":"b","status":"skipped","estimateMin":1}]}"#,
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
        }
    );
}

#[test]
fn summary_and_step_json_omit_both_removed_fields() {
    let document = ProgressFileDocument::parse_bounded(sample().as_bytes()).unwrap();
    let summary = serde_json::to_value(document.summary()).unwrap();
    assert!(summary.get("estimatedRemainingMs").is_none());
    assert_eq!(
        summary,
        serde_json::json!({"resolvedSteps": 1, "totalSteps": 3, "percentage": 33})
    );
    let steps = serde_json::to_value(&document).unwrap();
    let text = steps.to_string();
    assert!(!text.contains("estimatedEndAtMs"));
    assert!(!text.contains("estimatedRemainingMs"));
    assert!(text.contains("estimateMin"));
}

#[test]
fn report_request_is_flat_on_the_wire_and_has_no_whole_task_estimate() {
    let request: ProgressReportRequest = serde_json::from_str(
        r#"{"observedAtMs":1764070000123,"roundNumber":2,"progress":[{"index":1,"title":"Run tests","status":"running","estimateMin":5}]}"#,
    )
    .expect("flat envelope");
    assert_eq!(request.observed_at_ms, 1_764_070_000_123);
    assert_eq!(request.round_number, 2);
    assert_eq!(request.report.progress.len(), 1);
    assert_eq!(request.report.progress[0].estimate_min, 5);
    assert!(request.validate().is_ok());
    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        serde_json::json!({
            "observedAtMs": 1764070000123_i64,
            "roundNumber": 2,
            "progress": [{"index": 1, "title": "Run tests", "status": "running", "estimateMin": 5}]
        })
    );
    // An explicitly empty plan is valid on the wire too.
    let empty: ProgressReportRequest =
        serde_json::from_str(r#"{"observedAtMs":1,"roundNumber":1,"progress":[]}"#).unwrap();
    assert!(empty.validate().is_ok());
    // The Round is required on every report, and must be positive.
    assert!(
        serde_json::from_str::<ProgressReportRequest>(r#"{"observedAtMs":1,"progress":[]}"#)
            .is_err()
    );
    let zero = report(1, 0);
    assert!(matches!(
        zero.validate(),
        Err(ProgressValidationError::ZeroRound)
    ));
}

#[test]
fn report_envelope_rejects_unknown_top_level_fields_and_the_old_estimate() {
    // The HTTP envelope stays wire-shape strict. Unknown members are tolerated only in the
    // Harness-owned file, never beside `observedAtMs`/`progress` on the wire.
    let cases = [
        r#"{"observedAtMs":1,"roundNumber":1,"progress":[],"unknownField":7}"#,
        r#"{"unknownField":7,"observedAtMs":1,"roundNumber":1,"progress":[]}"#,
        r#"{"observedAtMs":5,"roundNumber":1,"progress":[{"index":1,"title":"t","status":"running","estimateMin":1}],"estimatedRemainingMs":20000}"#,
    ];
    for raw in cases {
        assert!(
            serde_json::from_str::<ProgressReportRequest>(raw).is_err(),
            "unknown or removed top-level fields must be rejected on the HTTP envelope"
        );
    }
}

#[test]
fn report_envelope_requires_estimate_min_on_every_step() {
    for raw in [
        r#"{"observedAtMs":5,"roundNumber":1,"progress":[{"index":1,"title":"t","status":"running"}]}"#,
        r#"{"observedAtMs":5,"roundNumber":1,"progress":[{"index":1,"title":"t","status":"running","estimateMin":null}]}"#,
    ] {
        assert!(
            serde_json::from_str::<ProgressReportRequest>(raw).is_err(),
            "estimateMin is required and cannot be null"
        );
    }
    let zero: ProgressReportRequest = serde_json::from_str(
        r#"{"observedAtMs":5,"roundNumber":1,"progress":[{"index":1,"title":"t","status":"running","estimateMin":0}]}"#,
    )
    .expect("the Hub envelope leaves full step validation to the Worker");
    // The Worker rejects zero before forwarding; the Hub only bounds the normalized report.
    assert!(zero.validate().is_ok());
}

#[test]
fn report_validation_bounds_only_the_normalized_known_fields() {
    let mut request = report(1, 1);
    request.report.progress.push(ProgressStep {
        index: 1,
        title: "t".into(),
        status: StepStatus::Pending,
        detail: Some("d".repeat(MAX_PROGRESS_REPORT_BYTES + 1)),
        estimate_min: 1,
        started_at_ms: None,
        ended_at_ms: None,
    });
    assert!(matches!(
        request.validate(),
        Err(ProgressValidationError::ReportTooLarge)
    ));
}

#[test]
fn normalized_limit_counts_the_required_step_estimate_text() {
    let empty_len = document_with_detail("").canonical_bytes().unwrap().len();
    // A detail that fills the report to exactly the limit including its estimate.
    let detail = "d".repeat(MAX_PROGRESS_REPORT_BYTES - empty_len);
    let exact = document_with_detail(&detail);
    assert_eq!(
        exact.canonical_bytes().unwrap().len(),
        MAX_PROGRESS_REPORT_BYTES
    );

    let oversized = document_with_detail(&(detail + "d"));
    let request = ProgressReportRequest {
        observed_at_ms: 1,
        round_number: 1,
        report: oversized,
    };
    assert!(matches!(
        request.validate(),
        Err(ProgressValidationError::ReportTooLarge)
    ));
}

#[test]
fn local_progress_command_is_task_scoped() {
    let command =
        protocol::parse_request(r#"{"operation":"progress","taskId":"ABCDEFGHJKMNPQRS"}"#)
            .expect("progress request");
    assert_eq!(command.task_id(), &TaskId::new("ABCDEFGHJKMNPQRS").unwrap());
    assert_eq!(command.kind(), "progress");
    assert_eq!(
        serde_json::to_value(LocalCommand::Progress {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap()
        })
        .unwrap(),
        serde_json::json!({ "operation": "progress", "taskId": "ABCDEFGHJKMNPQRS" })
    );
}

/// The canonical storage table names the same Progress and Result bounds the protocol enforces.
#[test]
fn storage_names_the_protocol_progress_and_result_bounds() {
    let storage = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/architecture/storage.md"
    ))
    .expect("read storage architecture");

    let row = |prefix: &str| {
        storage
            .lines()
            .find(|line| line.starts_with(prefix))
            .unwrap_or_else(|| panic!("storage.md is missing the {prefix} row"))
    };
    let kib = |bytes: usize| format!("{} KiB", bytes / 1024);

    let progress = row("| Progress size |");
    assert!(
        progress.contains(&format!("{} file", kib(MAX_PROGRESS_FILE_BYTES))),
        "the raw Progress file bound must not be swapped: {progress}"
    );
    assert!(
        progress.contains(&format!(
            "{} compact report",
            kib(MAX_PROGRESS_REPORT_BYTES)
        )),
        "the normalized Progress report bound must not be swapped: {progress}"
    );
    let result = row("| Result text size |");
    assert!(
        result.contains(&format!("{} |", kib(MAX_RESULT_BYTES))),
        "the Result bound must match MAX_RESULT_BYTES: {result}"
    );
}
