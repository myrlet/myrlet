//! Round, Progress, Result, and lifecycle-report fixtures for the standalone store test binaries.

use protocol::{
    CancelTaskRequest, LifecycleEvent, LifecycleReport, ProgressReportRequest, ResultReportRequest,
    RoundEndReason,
};

/// A single-Round Progress snapshot whose single step is `text`.
pub fn progress(observed_at_ms: i64, text: &str) -> ProgressReportRequest {
    serde_json::from_value(serde_json::json!({
        "observedAtMs": observed_at_ms,
        "roundNumber": 1,
        "progress": [{ "index": 1, "title": text, "status": "running", "estimateMin": 1 }],
    }))
    .unwrap()
}

/// A Result report for `text` (or a clear when `None`) at `observed_at_ms`.
pub fn result(observed_at_ms: i64, text: Option<&str>) -> ResultReportRequest {
    serde_json::from_value(serde_json::json!({ "observedAtMs": observed_at_ms, "text": text }))
        .unwrap()
}

/// A contiguous lifecycle report at `seq`.
pub fn report(seq: u64, now_ms: i64, event: LifecycleEvent) -> LifecycleReport {
    LifecycleReport {
        seq,
        observed_at_ms: now_ms,
        event,
    }
}

/// Begin Round 1 for a Task claimed `starting`.
pub fn begin_first(now_ms: i64) -> LifecycleReport {
    report(
        1,
        now_ms,
        LifecycleEvent::Begin {
            round_number: 1,
            request_id: None,
        },
    )
}

/// Settle the named open Round as idle at `seq`.
pub fn settle_idle(seq: u64, round_number: u32, now_ms: i64) -> LifecycleReport {
    report(
        seq,
        now_ms,
        LifecycleEvent::Settle {
            round_number,
            reason: RoundEndReason::Idle,
        },
    )
}

/// An empty CancelTaskRequest body.
pub fn cancel_request() -> CancelTaskRequest {
    serde_json::from_value(serde_json::json!({})).unwrap()
}
