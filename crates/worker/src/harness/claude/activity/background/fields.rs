//! Claude task patch precedence and native status vocabulary.

use crate::activity::{first_u64, string_field, ActivityStatus};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TaskFields {
    pub(super) description: Option<String>,
    pub(super) reported_status: Option<String>,
    pub(super) summary: Option<String>,
    pub(super) duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusHint {
    Running,
    Success,
    Failure,
}

impl TaskFields {
    pub(super) fn from_event(obj: &Map<String, Value>) -> Self {
        let patch = obj.get("patch").and_then(Value::as_object);
        let string = |key| {
            patch
                .and_then(|p| string_field(p, key))
                .or_else(|| string_field(obj, key))
                .map(str::to_owned)
        };
        let duration_keys = &["duration_ms", "durationMs"];
        Self {
            description: string("description"),
            reported_status: string("status"),
            summary: string("summary"),
            duration_ms: patch
                .and_then(|p| first_u64(p, duration_keys))
                .or_else(|| first_u64(obj, duration_keys)),
        }
    }

    pub(super) fn status(&self, subtype: &str) -> ActivityStatus {
        match subtype {
            "task_started" => ActivityStatus::Running,
            "task_notification" => ActivityStatus::Completed,
            _ => match self.reported_status.as_deref().and_then(status_hint) {
                Some(StatusHint::Success | StatusHint::Failure) => ActivityStatus::Completed,
                _ => ActivityStatus::Running,
            },
        }
    }

    pub(super) fn merge(&mut self, fields: Self, status: ActivityStatus) {
        self.description = fields.description.or(self.description.take());
        self.summary = fields.summary.or(self.summary.take());
        self.duration_ms = fields.duration_ms.or(self.duration_ms);
        let old = self.reported_status.as_deref().and_then(status_hint);
        match fields.reported_status {
            Some(new)
                if old != Some(StatusHint::Failure)
                    || status_hint(&new) == Some(StatusHint::Failure) =>
            {
                self.reported_status = Some(new)
            }
            None if status == ActivityStatus::Completed && old == Some(StatusHint::Running) => {
                self.reported_status = None
            }
            _ => {}
        }
    }
}

fn status_hint(status: &str) -> Option<StatusHint> {
    let status = status.trim().to_ascii_lowercase();
    match status.as_str() {
        "running" | "in_progress" | "in-progress" | "pending" | "queued" | "starting"
        | "started" | "active" => Some(StatusHint::Running),
        "completed" | "complete" | "succeeded" | "success" | "done" => Some(StatusHint::Success),
        "failed" | "failure" | "error" | "killed" | "cancelled" | "canceled" | "aborted"
        | "stopped" | "timeout" | "timed_out" | "timedout" | "interrupted" | "dead" => {
            Some(StatusHint::Failure)
        }
        _ => None,
    }
}
