//! Harness activity timeline, run record, and the upload/read wire DTOs
//! (`harness-integration.md#activity-capture`).
//!
//! Activity is parsed by the claiming Worker from the Harness's own structured stdout and
//! uploaded over Hub HTTP. It is upserted by `(taskId, seq)`, never changes Task status,
//! and is not a verdict. The synthetic startup prompt is not an Activity item: the
//! submitted Task prompt lives on the Task and the exact raw stdout lives in the archive.

use crate::id::TaskId;
use crate::inventory::ExecutorKind;
use serde::{Deserialize, Serialize};

/// One Activity timeline item. `seq` is assigned in order of first appearance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityItem {
    pub seq: u64,
    pub kind: ActivityKind,
    /// Assistant text for `message`, the error text for `error`, and the notification
    /// text for `notification`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Tool name, for a `toolCall`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Tool input, for a `toolCall`; file edits keep only path(s) and change kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    /// Tool output, for a `toolCall`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Whether the tool call reported an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
    /// Tool-call lifecycle status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ActivityStatus>,
}

/// Closed Activity item kinds: an assistant message, a tool call, a Harness error, or a
/// Harness notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityKind {
    Message,
    #[serde(rename = "toolCall")]
    ToolCall,
    Error,
    Notification,
}

/// Tool-call lifecycle as observed from the Harness output; unpaired calls end `unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityStatus {
    Running,
    Completed,
    Unknown,
}

/// One per-Task run record: the Executor kind, observed model and session, timings, and
/// normalized token usage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunRecord {
    pub executor_kind: ExecutorKind,
    /// Model read from the Harness output only; `null` when not emitted.
    pub model: Option<String>,
    /// Harness session/thread id; observational only, never reused to resume.
    pub session_id: Option<String>,
    /// Harness process spawn time on the Worker clock.
    pub started_at_ms: Option<i64>,
    /// Harness process exit time on the Worker clock.
    pub ended_at_ms: Option<i64>,
    pub usage: Option<Usage>,
}

/// Normalized token usage; any value a Harness does not emit stays `null`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Usage {
    /// Non-cached input tokens.
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    /// Codex only.
    pub reasoning_tokens: Option<u64>,
}

/// `POST /v1/worker/tasks/{taskId}/activity` request: the run record, Activity items, and
/// the optional Summary. `items` are upserted by `(taskId, seq)`; `run` merges field by
/// field; `harnessSummary` replaces the stored Summary when present.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityUploadRequest {
    pub run: Option<RunRecord>,
    #[serde(default)]
    pub items: Vec<ActivityItem>,
    pub harness_summary: Option<String>,
}

/// Acknowledgement of one Activity upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityUploadReceipt {
    pub task_id: TaskId,
    /// Items accepted by this upload (each replacing the row with its `seq`).
    pub stored: u64,
    /// Whether any stored Activity item row or run field or the Summary changed.
    pub changed: bool,
}

/// `GET /v1/tasks/{id}/activity?after=<seq>&limit=<n>` response: a `seq`-ordered page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityPage {
    pub task_id: TaskId,
    pub items: Vec<ActivityItem>,
    /// Cursor for the next page: pass as `after`. Only present when more items exist.
    pub next_seq: Option<u64>,
    /// `true` when more Activity items exist beyond this page.
    pub truncated: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(seq: u64, kind: ActivityKind) -> ActivityItem {
        ActivityItem {
            seq,
            kind,
            text: None,
            name: None,
            input: None,
            output: None,
            is_error: None,
            status: None,
        }
    }

    #[test]
    fn item_kinds_use_the_closed_camel_case_vocabulary() {
        assert_eq!(
            serde_json::to_value(ActivityKind::Message).unwrap(),
            "message"
        );
        assert_eq!(
            serde_json::to_value(ActivityKind::ToolCall).unwrap(),
            "toolCall"
        );
        assert_eq!(serde_json::to_value(ActivityKind::Error).unwrap(), "error");
        assert_eq!(
            serde_json::to_value(ActivityKind::Notification).unwrap(),
            "notification"
        );
        for dead in ["prompt", "tool_call", "result", "thinking"] {
            assert!(serde_json::from_value::<ActivityKind>(serde_json::json!(dead)).is_err());
        }
        assert_eq!(
            serde_json::to_value(ActivityStatus::Running).unwrap(),
            "running"
        );
        assert_eq!(
            serde_json::to_value(ActivityStatus::Completed).unwrap(),
            "completed"
        );
        assert_eq!(
            serde_json::to_value(ActivityStatus::Unknown).unwrap(),
            "unknown"
        );
    }

    #[test]
    fn message_and_tool_items_round_trip_with_camel_case_and_omitted_options() {
        let message = ActivityItem {
            text: Some("do the thing".into()),
            ..item(0, ActivityKind::Message)
        };
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(value["seq"], 0);
        assert_eq!(value["kind"], "message");
        assert_eq!(value["text"], "do the thing");
        assert!(value.get("name").is_none());
        assert_eq!(
            serde_json::from_value::<ActivityItem>(value).unwrap(),
            message
        );

        let error = ActivityItem {
            text: Some("model call failed".into()),
            ..item(3, ActivityKind::Error)
        };
        assert_eq!(serde_json::to_value(&error).unwrap()["kind"], "error");
        let notification = ActivityItem {
            text: Some("background task completed".into()),
            ..item(4, ActivityKind::Notification)
        };
        assert_eq!(
            serde_json::to_value(&notification).unwrap()["kind"],
            "notification"
        );

        let call = ActivityItem {
            name: Some("Read".into()),
            input: Some(r#"{"path":"src/lib.rs"}"#.into()),
            is_error: Some(false),
            status: Some(ActivityStatus::Completed),
            ..item(2, ActivityKind::ToolCall)
        };
        let value = serde_json::to_value(&call).unwrap();
        assert_eq!(value["kind"], "toolCall");
        assert_eq!(value["isError"], false);
        assert_eq!(value["status"], "completed");
        assert_eq!(serde_json::from_value::<ActivityItem>(value).unwrap(), call);
    }

    #[test]
    fn activity_items_reject_unknown_fields() {
        let raw = r#"{"seq":1,"kind":"message","text":"hi","timestampMs":1}"#;
        assert!(serde_json::from_str::<ActivityItem>(raw).is_err());
    }

    #[test]
    fn run_record_and_usage_round_trip_with_nullable_tokens() {
        let run = RunRecord {
            executor_kind: ExecutorKind::Codex,
            model: None,
            session_id: Some("thread_1".into()),
            started_at_ms: Some(1_764_070_000_000),
            ended_at_ms: Some(1_764_070_060_000),
            usage: Some(Usage {
                input_tokens: Some(1200),
                output_tokens: Some(340),
                cache_read_tokens: Some(0),
                cache_write_tokens: None,
                reasoning_tokens: Some(90),
            }),
        };
        let value = serde_json::to_value(&run).unwrap();
        assert_eq!(value["executorKind"], "codex");
        assert!(value["model"].is_null());
        assert_eq!(value["usage"]["inputTokens"], 1200);
        assert!(value["usage"]["cacheWriteTokens"].is_null());
        assert!(value["usage"]["reasoningTokens"].is_number());
        assert_eq!(serde_json::from_value::<RunRecord>(value).unwrap(), run);
        assert!(serde_json::from_str::<Usage>(r#"{"inputTokens":1,"costUsd":0.1}"#).is_err());
    }

    #[test]
    fn upload_body_defaults_items_and_round_trips() {
        let upload: ActivityUploadRequest =
            serde_json::from_str(r#"{"harnessSummary":"done"}"#).unwrap();
        assert!(upload.items.is_empty());
        assert!(upload.run.is_none());
        assert_eq!(upload.harness_summary.as_deref(), Some("done"));
        assert!(serde_json::from_str::<ActivityUploadRequest>(r#"{"unknownField":"d"}"#).is_err());
    }

    #[test]
    fn activity_page_and_receipt_serialize_camel_case() {
        let page = ActivityPage {
            task_id: TaskId::new("task_1"),
            items: vec![item(0, ActivityKind::Message)],
            next_seq: Some(1),
            truncated: true,
        };
        let value = serde_json::to_value(&page).unwrap();
        assert_eq!(value["taskId"], "task_1");
        assert_eq!(value["nextSeq"], 1);
        assert_eq!(value["truncated"], true);
        let receipt = ActivityUploadReceipt {
            task_id: TaskId::new("task_1"),
            stored: 3,
            changed: true,
        };
        assert_eq!(
            serde_json::to_value(&receipt).unwrap(),
            serde_json::json!({ "taskId": "task_1", "stored": 3, "changed": true })
        );
    }
}
