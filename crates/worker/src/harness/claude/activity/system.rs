//! Claude `system` records: session initialization, background-task reconciliation,
//! standalone notices, and reasoning-token estimates.

use serde_json::{Map, Value};

use protocol as p;

use crate::activity::{
    first_string, first_u64, lifecycle_event, notification_event, reasoning_event, string_field,
    ActivityEvent, ActivityStatus,
};

use super::{attach_parent, tag, with_parent, ClaudeParser, IGNORED_SYSTEM};

impl ClaudeParser {
    pub(super) fn push_system(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut crate::activity::RunFacts,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(subtype) = string_field(obj, "subtype") else {
            return;
        };
        match subtype {
            "init" => {
                if let Some(model) = string_field(obj, "model") {
                    facts.model = Some(model.to_owned());
                }
                if let Some(session) = string_field(obj, "session_id") {
                    // The first init fixes the session; a re-emitted init keeps it.
                    facts.session_id.get_or_insert_with(|| session.to_owned());
                }
                // A bidirectional process re-emits `init` at each turn; the session boundary
                // is opened once, like `thread/started` for Codex.
                if !self.session_started {
                    self.session_started = true;
                    out.push(with_parent(
                        lifecycle_event(p::LifecycleScope::Session, p::LifecyclePhase::Start),
                        parent,
                        "system",
                        Some("init"),
                        None,
                        timestamp,
                    ));
                }
                // The bidirectional process opens a native turn per `init`; the Session stays
                // open across all of them. Opening a turn voids the previous turn's outcome
                // until this turn's own terminal record arrives.
                if !self.turn_open {
                    self.turn_open = true;
                    facts.end_outcome = None;
                    out.push(with_parent(
                        lifecycle_event(p::LifecycleScope::Turn, p::LifecyclePhase::Start),
                        parent,
                        "system",
                        Some("init"),
                        None,
                        timestamp,
                    ));
                }
            }
            "task_started" => self.background.task_started(obj, parent, timestamp, out),
            "task_progress" => self.background.task_progress(obj, parent, timestamp, out),
            "task_updated" => self.background.task_updated(obj, parent, timestamp, out),
            "task_notification" => self
                .background
                .task_notification(obj, parent, timestamp, out),
            "background_tasks_changed" => self.background.snapshot(obj, parent, timestamp, out),
            "code_change_published" => {
                let provider = first_string(obj, &["provider"]);
                let identifier = first_string(obj, &["identifier", "change_id", "id"]);
                let action =
                    first_string(obj, &["action"]).unwrap_or_else(|| "published".to_owned());
                let url = first_string(obj, &["url"]);
                let text = match (&provider, &identifier) {
                    (Some(provider), Some(id)) => format!("{provider} {action} {id}"),
                    _ => format!("code change {action}"),
                };
                let mut event = notification_event(p::NotificationData {
                    text,
                    action: Some(action),
                    provider,
                    identifier,
                    url,
                });
                event.timestamp_ms = timestamp;
                tag(&mut event, "system", Some("code_change_published"), None);
                attach_parent(&mut event, parent);
                out.push(event);
            }
            "thinking_tokens" => {
                // Estimates are only attributable when the event names a block. Otherwise the
                // estimate stays run-scoped and the raw archive keeps it.
                if let Some(block) = first_string(obj, &["block_id", "thinking_id", "id"]) {
                    let tokens = first_u64(obj, &["estimated_tokens", "estimatedTokens"]);
                    if let Some(tokens) = tokens {
                        let mut event = reasoning_event(
                            Some(format!("think:{block}")),
                            p::ReasoningData {
                                status: ActivityStatus::Running,
                                text: None,
                                display_summary: None,
                                duration_ms: None,
                                estimated_tokens: Some(tokens),
                            },
                        );
                        event.timestamp_ms = timestamp;
                        tag(&mut event, "system", Some("thinking_tokens"), Some(block));
                        attach_parent(&mut event, parent);
                        out.push(event);
                    }
                }
            }
            other if IGNORED_SYSTEM.contains(&other) => {}
            other => self.unknown_event("system", Some(other), parent, timestamp, out),
        }
    }
}
