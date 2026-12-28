//! Claude background-task Activity reconciliation.
//!
//! Claude reports foreground and background task lifecycle through the same `system`
//! subtypes. Explicit foreground records are excluded from Activity while their real tool
//! calls remain. True background records share one `bg:<task_id>` correlation key across
//! starts, progress, updates, notifications and the authoritative live-set snapshot.

use std::collections::{BTreeMap, BTreeSet};

use protocol as p;
use serde_json::{Map, Value};

use crate::activity::{
    background_task_event, bool_field, first_string, first_u64, string_field, ActivityEvent,
    ActivityStatus,
};

use super::{attach_parent, tag};

#[derive(Debug, Default)]
pub(super) struct BackgroundActivity {
    tasks: BTreeMap<String, TaskState>,
    /// Task ids explicitly reported as foreground. Their paired lifecycle records never
    /// create or update a background item.
    foreground: BTreeSet<String>,
    /// Once an authoritative live-set snapshot arrives, unknown progress-only records are
    /// not enough to create a new background item.
    snapshot_seen: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskState {
    status: ActivityStatus,
    description: Option<String>,
    reported_status: Option<String>,
    summary: Option<String>,
    duration_ms: Option<u64>,
    timestamp_ms: Option<i64>,
}

#[derive(Debug, Default)]
struct TaskFields {
    description: Option<String>,
    reported_status: Option<String>,
    summary: Option<String>,
    duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusHint {
    Running,
    Terminal,
}

impl TaskFields {
    fn from_event(obj: &Map<String, Value>) -> Self {
        let patch = obj.get("patch").and_then(Value::as_object);
        Self {
            description: patch_string(patch, obj, &["description"]),
            reported_status: patch_string(patch, obj, &["status"]),
            summary: patch_string(patch, obj, &["summary"]),
            duration_ms: patch_u64(patch, obj, &["duration_ms", "durationMs"]),
        }
    }
}

impl BackgroundActivity {
    pub(super) fn task_started(
        &mut self,
        obj: &Map<String, Value>,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        if self.excluded_foreground(obj, "task_started", parent, timestamp, out) {
            return;
        }
        let id = task_id(obj);
        let fields = TaskFields::from_event(obj);
        let Some(id) = id else {
            out.push(keyless_event(
                fields,
                ActivityStatus::Running,
                "task_started",
                parent,
                timestamp,
            ));
            return;
        };
        if self
            .tasks
            .get(id)
            .is_some_and(|state| state.status != ActivityStatus::Running)
        {
            return;
        }
        // Once an authoritative live-set snapshot exists, a per-task edge for an unknown
        // id cannot resurrect a task removed from that snapshot; the next snapshot is the
        // evidence that creates a new live background row.
        if self.snapshot_seen && !self.tasks.contains_key(id) {
            return;
        }
        self.record(
            id,
            fields,
            "task_started",
            parent,
            timestamp,
            out,
            false,
            false,
        );
    }

    pub(super) fn task_progress(
        &mut self,
        obj: &Map<String, Value>,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        if self.excluded_foreground(obj, "task_progress", parent, timestamp, out) {
            return;
        }
        let id = task_id(obj);
        let fields = TaskFields::from_event(obj);
        let Some(id) = id else {
            let status = event_status(&fields, false, true);
            out.push(keyless_event(
                fields,
                status,
                "task_progress",
                parent,
                timestamp,
            ));
            return;
        };
        if !self.tasks.contains_key(id) && self.snapshot_seen {
            return;
        }
        self.record(
            id,
            fields,
            "task_progress",
            parent,
            timestamp,
            out,
            false,
            true,
        );
    }

    pub(super) fn task_updated(
        &mut self,
        obj: &Map<String, Value>,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        if self.excluded_foreground(obj, "task_updated", parent, timestamp, out) {
            return;
        }
        let id = task_id(obj);
        let fields = TaskFields::from_event(obj);
        let status = event_status(&fields, false, true);
        let Some(id) = id else {
            out.push(keyless_event(
                fields,
                status,
                "task_updated",
                parent,
                timestamp,
            ));
            return;
        };
        // After an authoritative live-set snapshot, a delayed per-task update for an
        // unknown id must not create a ghost row unless it explicitly reports a terminal
        // outcome; the next snapshot is the evidence that creates a new live row.
        if !self.tasks.contains_key(id) && self.snapshot_seen && status != ActivityStatus::Completed
        {
            return;
        }
        self.record(
            id,
            fields,
            "task_updated",
            parent,
            timestamp,
            out,
            false,
            true,
        );
    }

    pub(super) fn task_notification(
        &mut self,
        obj: &Map<String, Value>,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        if self.excluded_foreground(obj, "task_notification", parent, timestamp, out) {
            return;
        }
        let id = task_id(obj);
        let fields = TaskFields::from_event(obj);
        let Some(id) = id else {
            out.push(keyless_event(
                fields,
                ActivityStatus::Completed,
                "task_notification",
                parent,
                timestamp,
            ));
            return;
        };
        self.record(
            id,
            fields,
            "task_notification",
            parent,
            timestamp,
            out,
            true,
            true,
        );
    }

    pub(super) fn snapshot(
        &mut self,
        obj: &Map<String, Value>,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(tasks) = obj.get("tasks").and_then(Value::as_array) else {
            return;
        };
        let mut present = BTreeSet::new();
        for task in tasks {
            let Some(task) = task.as_object() else {
                continue;
            };
            let Some(id) = task_id(task) else {
                continue;
            };
            present.insert(id.to_owned());
            if self.foreground.contains(id) {
                continue;
            }
            let fields = TaskFields::from_event(task);
            self.record(
                id,
                fields,
                "background_tasks_changed",
                parent,
                timestamp,
                out,
                false,
                true,
            );
        }
        let closed: Vec<String> = self
            .tasks
            .iter()
            .filter(|(id, state)| {
                !self.foreground.contains(*id)
                    && state.status == ActivityStatus::Running
                    && !present.contains(*id)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in closed {
            if let Some(state) = self.tasks.get_mut(&id) {
                state.status = ActivityStatus::Incomplete;
                out.push(make_event(&id, state, "background_tasks_changed", parent));
            }
        }
        self.snapshot_seen = true;
    }

    /// Apply an explicit foreground/background flag.
    ///
    /// Returns whether this record must not create or update a background row. An explicit
    /// move to background clears the foreground exclusion so the next authoritative snapshot
    /// (or a pre-snapshot edge) can record the task. A later explicit foreground record
    /// closes a row that was opened before that fact was known.
    fn excluded_foreground(
        &mut self,
        obj: &Map<String, Value>,
        source_subtype: &str,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) -> bool {
        let id = task_id(obj);
        match explicit_background(obj) {
            Some(true) => {
                if let Some(id) = id {
                    self.foreground.remove(id);
                }
                false
            }
            Some(false) => {
                if let Some(id) = id {
                    self.foreground.insert(id.to_owned());
                    self.demote_foreground_row(id, source_subtype, parent, timestamp, out);
                }
                true
            }
            None => id.is_some_and(|id| self.foreground.contains(id)),
        }
    }

    fn demote_foreground_row(
        &mut self,
        id: &str,
        source_subtype: &str,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(state) = self.tasks.get_mut(id) else {
            return;
        };
        if state.status != ActivityStatus::Running {
            return;
        }
        state.status = ActivityStatus::Incomplete;
        state.timestamp_ms = match (state.timestamp_ms, timestamp) {
            (Some(existing), Some(observed)) => Some(existing.max(observed)),
            (existing, observed) => existing.or(observed),
        };
        let state = state.clone();
        out.push(make_event(id, &state, source_subtype, parent));
    }

    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        id: &str,
        fields: TaskFields,
        source_subtype: &str,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
        terminal_event: bool,
        accept_terminal_status: bool,
    ) {
        let incoming_terminal = event_status(&fields, terminal_event, accept_terminal_status)
            == ActivityStatus::Completed;
        if let Some(existing) = self.tasks.get(id).cloned() {
            match existing.status {
                ActivityStatus::Completed => {
                    // A terminal row is never revived or closed again. A later terminal
                    // observation may enrich summary/duration, and a failure status is not
                    // overwritten by a success-looking one.
                    if !incoming_terminal {
                        return;
                    }
                    let mut state = existing;
                    let before = state.clone();
                    state.timestamp_ms = state.timestamp_ms.or(timestamp);
                    merge_metadata(&mut state, fields, true);
                    if state != before {
                        self.tasks.insert(id.to_owned(), state.clone());
                        out.push(make_event(id, &state, source_subtype, parent));
                    }
                }
                ActivityStatus::Incomplete => {
                    // A row closed by snapshot disappearance may only be concluded by new
                    // terminal evidence; a late running update cannot revive it.
                    if !incoming_terminal {
                        return;
                    }
                    let mut state = existing;
                    state.status = ActivityStatus::Completed;
                    state.timestamp_ms = state.timestamp_ms.or(timestamp);
                    merge_terminal_status(&mut state, fields);
                    self.tasks.insert(id.to_owned(), state.clone());
                    out.push(make_event(id, &state, source_subtype, parent));
                }
                ActivityStatus::Running => {
                    let mut state = existing;
                    let before = state.clone();
                    state.timestamp_ms = state.timestamp_ms.or(timestamp);
                    state.status = if incoming_terminal {
                        ActivityStatus::Completed
                    } else {
                        ActivityStatus::Running
                    };
                    merge_metadata(&mut state, fields, incoming_terminal);
                    if state != before {
                        self.tasks.insert(id.to_owned(), state.clone());
                        out.push(make_event(id, &state, source_subtype, parent));
                    }
                }
            }
        } else {
            let status = if incoming_terminal {
                ActivityStatus::Completed
            } else {
                ActivityStatus::Running
            };
            let state = TaskState {
                status,
                description: fields.description,
                reported_status: fields.reported_status,
                summary: fields.summary,
                duration_ms: fields.duration_ms,
                timestamp_ms: timestamp,
            };
            self.tasks.insert(id.to_owned(), state.clone());
            out.push(make_event(id, &state, source_subtype, parent));
        }
    }
}

fn task_id(obj: &Map<String, Value>) -> Option<&str> {
    string_field(obj, "task_id")
        .or_else(|| string_field(obj, "taskId"))
        .filter(|id| !id.trim().is_empty())
}

fn explicit_background(obj: &Map<String, Value>) -> Option<bool> {
    let patch = obj.get("patch").and_then(Value::as_object);
    patch
        .and_then(background_bool)
        .or_else(|| background_bool(obj))
}

fn background_bool(obj: &Map<String, Value>) -> Option<bool> {
    bool_field(obj, "is_backgrounded").or_else(|| bool_field(obj, "isBackgrounded"))
}

fn patch_string(
    patch: Option<&Map<String, Value>>,
    obj: &Map<String, Value>,
    keys: &[&str],
) -> Option<String> {
    patch
        .and_then(|patch| first_string(patch, keys))
        .or_else(|| first_string(obj, keys))
}

fn patch_u64(
    patch: Option<&Map<String, Value>>,
    obj: &Map<String, Value>,
    keys: &[&str],
) -> Option<u64> {
    patch
        .and_then(|patch| {
            keys.iter()
                .find_map(|key| patch.get(*key).and_then(Value::as_u64))
        })
        .or_else(|| first_u64(obj, keys))
}

fn status_hint(status: Option<&str>) -> Option<StatusHint> {
    let status = status?.trim().to_ascii_lowercase();
    match status.as_str() {
        "running" | "in_progress" | "in-progress" | "pending" | "queued" | "starting"
        | "started" | "active" => Some(StatusHint::Running),
        "completed" | "complete" | "succeeded" | "success" | "done" | "failed" | "failure"
        | "error" | "killed" | "cancelled" | "canceled" | "aborted" | "stopped" | "timeout"
        | "timed_out" | "timedout" | "interrupted" | "dead" => Some(StatusHint::Terminal),
        _ => None,
    }
}

fn is_running_status(status: &str) -> bool {
    status_hint(Some(status)) == Some(StatusHint::Running)
}

fn is_failure_status(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "failed"
            | "failure"
            | "error"
            | "killed"
            | "cancelled"
            | "canceled"
            | "aborted"
            | "stopped"
            | "timeout"
            | "timed_out"
            | "timedout"
            | "interrupted"
            | "dead"
    )
}

fn event_status(
    fields: &TaskFields,
    terminal_event: bool,
    accept_terminal: bool,
) -> ActivityStatus {
    if terminal_event
        || (accept_terminal
            && status_hint(fields.reported_status.as_deref()) == Some(StatusHint::Terminal))
    {
        ActivityStatus::Completed
    } else {
        ActivityStatus::Running
    }
}

fn merge_metadata(state: &mut TaskState, fields: TaskFields, incoming_terminal: bool) {
    if let Some(description) = fields.description {
        state.description = Some(description);
    }
    if let Some(summary) = fields.summary {
        state.summary = Some(summary);
    }
    if let Some(duration_ms) = fields.duration_ms {
        state.duration_ms = Some(duration_ms);
    }
    match fields.reported_status {
        Some(status) => {
            let replace = match &state.reported_status {
                Some(old) => !is_failure_status(old) || is_failure_status(&status),
                None => true,
            };
            if replace {
                state.reported_status = Some(status);
            }
        }
        None if incoming_terminal
            && state
                .reported_status
                .as_deref()
                .is_some_and(is_running_status) =>
        {
            state.reported_status = None;
        }
        None => {}
    }
}

fn merge_terminal_status(state: &mut TaskState, fields: TaskFields) {
    merge_metadata(state, fields, true);
}

fn make_event(
    id: &str,
    state: &TaskState,
    source_subtype: &str,
    parent: Option<&str>,
) -> ActivityEvent {
    let mut event = background_task_event(
        Some(format!("bg:{id}")),
        p::BackgroundTaskData {
            task_id: id.to_owned(),
            status: state.status,
            description: state.description.clone(),
            reported_status: state.reported_status.clone(),
            summary: state.summary.clone(),
            duration_ms: state.duration_ms,
        },
    );
    event.timestamp_ms = state.timestamp_ms;
    tag(
        &mut event,
        "system",
        Some(source_subtype),
        Some(id.to_owned()),
    );
    attach_parent(&mut event, parent);
    event
}

fn keyless_event(
    fields: TaskFields,
    status: ActivityStatus,
    source_subtype: &str,
    parent: Option<&str>,
    timestamp: Option<i64>,
) -> ActivityEvent {
    let mut event = background_task_event(
        None,
        p::BackgroundTaskData {
            task_id: "unknown".to_owned(),
            status,
            description: fields.description,
            reported_status: fields.reported_status,
            summary: fields.summary,
            duration_ms: fields.duration_ms,
        },
    );
    event.timestamp_ms = timestamp;
    tag(&mut event, "system", Some(source_subtype), None);
    attach_parent(&mut event, parent);
    event
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn obj(value: Value) -> Map<String, Value> {
        value.as_object().expect("object").clone()
    }

    fn keys(events: &[ActivityEvent]) -> Vec<Option<&str>> {
        events.iter().map(|event| event.key.as_deref()).collect()
    }

    #[test]
    fn moving_a_foreground_task_to_the_background_records_it() {
        let mut activity = BackgroundActivity::default();
        let mut out = Vec::new();
        activity.task_started(
            &obj(json!({"task_id":"agent","is_backgrounded":false})),
            None,
            Some(1),
            &mut out,
        );
        activity.task_progress(
            &obj(json!({"task_id":"agent","summary":"still foreground"})),
            None,
            Some(2),
            &mut out,
        );
        assert!(out.is_empty(), "foreground lifecycle stays out of Activity");
        activity.task_updated(
            &obj(json!({"task_id":"agent","patch":{"is_backgrounded":true,"description":"moved"}})),
            None,
            Some(3),
            &mut out,
        );
        assert_eq!(keys(&out), vec![Some("bg:agent")]);
        assert_eq!(out[0].status, Some(ActivityStatus::Running));

        out.clear();
        activity.snapshot(
            &obj(json!({"tasks":[{"task_id":"agent","description":"moved"}]})),
            None,
            Some(4),
            &mut out,
        );
        assert!(out.is_empty(), "the same live task is not duplicated");
    }

    #[test]
    fn a_foreground_id_stays_out_of_the_snapshot_until_it_moves() {
        let mut activity = BackgroundActivity::default();
        let mut out = Vec::new();
        activity.task_started(
            &obj(json!({"task_id":"agent","is_backgrounded":false})),
            None,
            None,
            &mut out,
        );
        activity.snapshot(
            &obj(json!({"tasks":[{"task_id":"agent"}]})),
            None,
            None,
            &mut out,
        );
        assert!(out.is_empty());
        activity.task_updated(
            &obj(json!({"task_id":"agent","patch":{"is_backgrounded":true}})),
            None,
            None,
            &mut out,
        );
        assert!(
            out.is_empty(),
            "after a snapshot, the next live set owns a newly backgrounded id"
        );
        activity.snapshot(
            &obj(json!({"tasks":[{"task_id":"agent","description":"now background"}]})),
            None,
            None,
            &mut out,
        );
        assert_eq!(keys(&out), vec![Some("bg:agent")]);
    }

    #[test]
    fn an_early_progress_row_is_closed_when_the_task_is_foreground() {
        let mut activity = BackgroundActivity::default();
        let mut out = Vec::new();
        activity.task_progress(
            &obj(json!({"task_id":"tool","summary":"started"})),
            None,
            Some(10),
            &mut out,
        );
        activity.task_started(
            &obj(json!({"task_id":"tool","is_backgrounded":false})),
            None,
            Some(11),
            &mut out,
        );
        assert_eq!(keys(&out), vec![Some("bg:tool"), Some("bg:tool")]);
        assert_eq!(out[0].status, Some(ActivityStatus::Running));
        assert_eq!(out[1].status, Some(ActivityStatus::Incomplete));
        assert_eq!(out[1].timestamp_ms, Some(11));
        out.clear();
        activity.task_notification(
            &obj(json!({"task_id":"tool","status":"completed"})),
            None,
            Some(12),
            &mut out,
        );
        assert!(
            out.is_empty(),
            "foreground exclusion survives the correction"
        );
    }

    #[test]
    fn blank_task_ids_do_not_share_one_background_row() {
        let mut activity = BackgroundActivity::default();
        let mut out = Vec::new();
        activity.task_started(
            &obj(json!({"task_id":"   ","description":"one"})),
            None,
            None,
            &mut out,
        );
        activity.task_started(
            &obj(json!({"taskId":"","description":"two"})),
            None,
            None,
            &mut out,
        );
        assert_eq!(keys(&out), vec![None, None]);
        assert_eq!(out.len(), 2);
    }
}
