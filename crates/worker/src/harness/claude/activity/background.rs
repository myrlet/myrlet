//! Claude background-task Activity reconciliation.
//!
//! Claude reports foreground and background task lifecycle through the same `system`
//! subtypes. Explicit foreground records are excluded from Activity while their real tool
//! calls remain. True background records share one `bg:<task_id>` correlation key across
//! starts, progress, updates, notifications and the authoritative live-set snapshot.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use protocol as p;
use serde_json::{Map, Value};

use crate::activity::{
    background_task_event, bool_field, string_field, ActivityEvent, ActivityStatus, RecentKeys,
};

use super::{attach_parent, tag};

mod fields;
use fields::TaskFields;

#[derive(Debug, Default)]
pub(super) struct BackgroundActivity {
    tasks: BTreeMap<String, TaskState>,
    /// Completed task ids in FIFO order. Running tasks stay pinned in `tasks` outside this
    /// window, so completed calls cannot evict an active task.
    recent: RecentKeys,
    /// Task ids explicitly reported as foreground. Their paired lifecycle records never
    /// create or update a background item.
    foreground: Foreground,
    /// Once an authoritative live-set snapshot arrives, unknown progress-only records are
    /// not enough to create a new background item.
    snapshot_seen: bool,
}

#[derive(Debug, Default)]
struct Foreground {
    /// Foreground tasks that have not yet reported a terminal status stay pinned.
    active: HashSet<String>,
    /// Recently finished foreground ids, bounded so late paired records remain excluded.
    recent: RecentKeys,
}

impl Foreground {
    fn contains(&self, id: &str) -> bool {
        self.active.contains(id) || self.recent.contains(id)
    }

    fn activate(&mut self, id: &str) {
        self.recent.remove(id);
        self.active.insert(id.to_owned());
    }

    fn finish(&mut self, id: &str) {
        self.active.remove(id);
        self.recent.remember(id.to_owned());
    }

    fn remove(&mut self, id: &str) {
        self.active.remove(id);
        self.recent.remove(id);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskState {
    status: ActivityStatus,
    fields: TaskFields,
    timestamp_ms: Option<i64>,
}

impl BackgroundActivity {
    pub(super) fn task_event(
        &mut self,
        subtype: &str,
        obj: &Map<String, Value>,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let id = task_id(obj);
        let fields = TaskFields::from_event(obj);
        let status = fields.status(subtype);
        let background = explicit_background(obj);
        if self.excluded_foreground(id, background, status == ActivityStatus::Completed) {
            if background == Some(false) {
                if let Some(id) = id {
                    self.demote_foreground_row(id, subtype, parent, timestamp, out);
                }
            }
            return;
        }
        let unknown = id.is_some_and(|id| !self.tasks.contains_key(id));
        // Once the completed-task window is full, an unknown non-start record may belong to
        // an evicted terminal task. Do not let that correlation-only record recreate it.
        if unknown
            && self.recent.at_capacity()
            && subtype != "task_started"
            && background != Some(true)
        {
            return;
        }
        // Only notifications and explicitly terminal updates can add an unknown
        // task after a live-set snapshot. Even terminal progress must wait.
        if self.snapshot_seen
            && unknown
            && !(status == ActivityStatus::Completed
                && matches!(subtype, "task_updated" | "task_notification"))
        {
            return;
        }
        self.record(
            id,
            TaskState {
                status,
                fields,
                timestamp_ms: timestamp,
            },
            subtype,
            parent,
            out,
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
            present.insert(id);
            if self.foreground.contains(id) {
                continue;
            }
            let fields = TaskFields::from_event(task);

            self.record(
                Some(id),
                TaskState {
                    status: fields.status("background_tasks_changed"),
                    fields,
                    timestamp_ms: timestamp,
                },
                "background_tasks_changed",
                parent,
                out,
            );
        }
        let mut terminated = Vec::new();
        for (id, state) in &mut self.tasks {
            if state.status == ActivityStatus::Running
                && !self.foreground.contains(id)
                && !present.contains(id.as_str())
            {
                state.status = ActivityStatus::Incomplete;
                terminated.push(id.clone());
                out.push(make_event(
                    Some(id),
                    state,
                    "background_tasks_changed",
                    parent,
                ));
            }
        }
        self.snapshot_seen = true;
        for id in terminated {
            self.remember_completed(&id);
        }
    }

    /// Apply an explicit foreground/background flag.
    ///
    /// Returns whether this record must not create or update a background row. An explicit
    /// move to background clears the foreground exclusion so the next authoritative snapshot
    /// (or a pre-snapshot edge) can record the task. A later explicit foreground record
    /// closes a row that was opened before that fact was known.
    fn excluded_foreground(
        &mut self,
        id: Option<&str>,
        background: Option<bool>,
        terminal: bool,
    ) -> bool {
        match background {
            Some(true) => {
                if let Some(id) = id {
                    self.foreground.remove(id);
                }
                false
            }
            Some(false) => {
                if let Some(id) = id {
                    if terminal {
                        self.foreground.finish(id);
                    } else {
                        self.foreground.activate(id);
                    }
                }
                true
            }
            None => id.is_some_and(|id| {
                if self.foreground.contains(id) {
                    if terminal {
                        self.foreground.finish(id);
                    }
                    true
                } else {
                    false
                }
            }),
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
        let mut demoted = false;
        if let Some(state) = self.tasks.get_mut(id) {
            if state.status != ActivityStatus::Running {
                return;
            }
            state.status = ActivityStatus::Incomplete;
            state.timestamp_ms = match (state.timestamp_ms, timestamp) {
                (Some(existing), Some(observed)) => Some(existing.max(observed)),
                (existing, observed) => existing.or(observed),
            };
            out.push(make_event(Some(id), state, source_subtype, parent));
            demoted = true;
        }
        if demoted {
            self.remember_completed(id);
        }
    }

    fn record(
        &mut self,
        id: Option<&str>,
        incoming: TaskState,
        subtype: &str,
        parent: Option<&str>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(id) = id else {
            out.push(make_event(None, &incoming, subtype, parent));
            return;
        };
        let mut terminal = false;
        if let Some(state) = self.tasks.get_mut(id) {
            // A closed row accepts terminal enrichment but never returns to running.
            if state.status != ActivityStatus::Running
                && incoming.status != ActivityStatus::Completed
            {
                return;
            }
            let before = state.clone();
            state.status = incoming.status;
            state.timestamp_ms = state.timestamp_ms.or(incoming.timestamp_ms);
            state.fields.merge(incoming.fields, incoming.status);
            if *state != before {
                out.push(make_event(Some(id), state, subtype, parent));
                terminal = state.status != ActivityStatus::Running;
            }
        } else {
            out.push(make_event(Some(id), &incoming, subtype, parent));
            terminal = incoming.status != ActivityStatus::Running;
            self.tasks.insert(id.to_owned(), incoming);
        }
        if terminal {
            self.remember_completed(id);
        }
    }

    fn remember_completed(&mut self, id: &str) {
        if let Some(evicted) = self.recent.remember(id.to_owned()) {
            self.tasks.remove(&evicted);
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

fn make_event(
    id: Option<&str>,
    state: &TaskState,
    source_subtype: &str,
    parent: Option<&str>,
) -> ActivityEvent {
    let mut event = background_task_event(
        id.map(|id| format!("bg:{id}")),
        p::BackgroundTaskData {
            task_id: id.unwrap_or("unknown").to_owned(),
            status: state.status,
            description: state.fields.description.clone(),
            reported_status: state.fields.reported_status.clone(),
            summary: state.fields.summary.clone(),
            duration_ms: state.fields.duration_ms,
        },
    );
    event.timestamp_ms = state.timestamp_ms;
    tag(
        &mut event,
        "system",
        Some(source_subtype),
        id.map(str::to_owned),
    );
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
        activity.task_event(
            "task_started",
            &obj(json!({"task_id":"agent","is_backgrounded":false})),
            None,
            Some(1),
            &mut out,
        );
        activity.task_event(
            "task_progress",
            &obj(json!({"task_id":"agent","summary":"still foreground"})),
            None,
            Some(2),
            &mut out,
        );
        assert!(out.is_empty(), "foreground lifecycle stays out of Activity");
        activity.task_event(
            "task_updated",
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
        activity.task_event(
            "task_started",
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
        activity.task_event(
            "task_updated",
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
        activity.task_event(
            "task_progress",
            &obj(json!({"task_id":"tool","summary":"started"})),
            None,
            Some(10),
            &mut out,
        );
        activity.task_event(
            "task_started",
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
        activity.task_event(
            "task_notification",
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
        activity.task_event(
            "task_started",
            &obj(json!({"task_id":"   ","description":"one"})),
            None,
            None,
            &mut out,
        );
        activity.task_event(
            "task_started",
            &obj(json!({"taskId":"","description":"two"})),
            None,
            None,
            &mut out,
        );
        assert_eq!(keys(&out), vec![None, None]);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn late_terminal_progress_needs_a_known_id_but_an_update_can_create_one() {
        let mut activity = BackgroundActivity::default();
        let mut out = Vec::new();
        activity.snapshot(&obj(json!({"tasks":[]})), None, None, &mut out);
        let task = obj(json!({"taskId":"late","status":"running","patch":{"status":" DEAD "}}));
        activity.task_event("task_progress", &task, None, None, &mut out);
        assert!(out.is_empty());
        activity.task_event("task_updated", &task, None, None, &mut out);
        assert_eq!(keys(&out), [Some("bg:late")]);
        assert_eq!(out[0].status, Some(ActivityStatus::Completed));
    }
}
